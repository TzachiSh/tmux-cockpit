//! What an agent does (#3281): one tool call as its kind, a short word such as `Run`, and the text of what it
//! works on. The one place that names a call, for the board, `info` and Explain. The text is an agent's, so
//! each goes through [`safe`].

use crate::ask::model::Ask;
use crate::panel::redact::{HIDDEN, redact_clean};
use crate::panel::view::unmark;
use crate::pick::clean;
use serde_json::Value;
use std::cell::LazyCell;
use std::rc::Rc;

/// Who gets a message whose address names no agent the board knows.
const ANOTHER: &str = "another agent";

/// The tools whose call is itself a question to the user.
const ASK: &str = "AskUserQuestion";
use crate::ask::model::PLAN;

/// A line of text as cockpit may show it: secrets hidden (claim 5), then made safe to draw on one line.
pub(crate) fn safe(line: &str) -> String {
    clean(&redact_clean(line).0).trim().to_string()
}

/// The most characters of a text that is kept.
const MOST: usize = 2000;

/// All of `text` on one line. It is hidden as one line and in one go, as a private key, the value under `password:` and
/// the one of `--token` may stand on another line than what tells them.
fn flat(text: &str) -> String {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    safe(&lines.join(" "))
}

/// `text`, its secrets hidden already, in [`MOST`] characters, with `…` where it goes on. A `[hidden]` stays whole.
fn cut(text: String) -> String {
    let Some((end, _)) = text.char_indices().nth(MOST) else {
        return text;
    };
    let whole = text.match_indices(HIDDEN).find(|(at, h)| (at + 1..at + h.len()).contains(&end));
    format!("{}\u{2026}", &text[..whole.map_or(end, |(at, _)| at)])
}

/// [`flat`], [`cut`].
pub(crate) fn whole(text: &str) -> String {
    cut(flat(text))
}

/// [`flat`], without the marks around bold words and code, [`cut`]: what an agent said, for one line. The marks go after
/// the secrets are hidden, as they may be what tells where a secret ends.
pub(crate) fn spoken(text: &str) -> String {
    cut(unmark(&flat(text)))
}

/// What an agent wrote, as it is, until it is first shown: then it becomes the words `T`, once, and the raw text is
/// gone. So of all that a transcript holds only the newest is hidden, which costs far more than to read it. The raw
/// text has no other way out than [`Raw::shown`]: this type can't be drawn, printed or written.
pub(super) struct Raw<T>(Rc<LazyCell<T, Box<dyn FnOnce() -> T>>>);

impl<T: 'static> Raw<T> {
    fn new(shown: impl FnOnce() -> T + 'static) -> Self {
        Raw(Rc::new(LazyCell::new(Box::new(shown))))
    }

    pub(super) fn shown(&self) -> &T {
        &self.0
    }
}

impl<T> Clone for Raw<T> {
    fn clone(&self) -> Self {
        Raw(self.0.clone())
    }
}

impl Raw<String> {
    pub(super) fn text(text: &str) -> Self {
        let text = text.to_string();
        Raw::new(move || spoken(&text))
    }
}

impl Raw<Call> {
    pub(super) fn call(name: &str, input: &Value) -> Self {
        let (name, input) = (name.to_string(), input.clone());
        Raw::new(move || Call::read(&name, &input))
    }
}

impl Raw<Option<Asked>> {
    pub(super) fn asked(ask: &Ask) -> Self {
        let ask = ask.clone();
        Raw::new(move || Asked::of(&ask))
    }
}

/// The first question of an ask, all of it, as the board and the info screen show it.
#[derive(Clone, Debug, PartialEq)]
pub struct Asked {
    pub text: String,
    /// the names of its choices
    pub choices: Vec<String>,
    /// how many questions the ask has
    pub of: usize,
}

impl Asked {
    pub(super) fn of(a: &Ask) -> Option<Asked> {
        let q = a.questions.first()?;
        Some(Asked {
            text: spoken(&q.text),
            choices: q.options.iter().map(|o| spoken(&o.label)).collect(),
            of: a.questions.len(),
        })
    }
}

/// How a call ended, when that is worth a word: [`End::of`] reads it from the row of its result.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum End {
    /// no result yet, or one that went well: the kind and the text claim neither
    #[default]
    Plain,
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
            _ => End::Plain,
        }
    }
}

/// A shell command of an agent, its secrets hidden.
#[derive(Clone, Debug, Default, PartialEq, Hash)]
pub struct Command {
    /// the id of its task when it runs in the background, else empty
    pub id: String,
    /// the agent's words for it, empty when it gave none
    pub desc: String,
    /// the line that says what it does ([`command`])
    pub line: String,
    /// all of it
    pub whole: String,
    /// the unix second of the agent's call
    pub at: Option<u64>,
}

/// One tool call.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Call {
    name: String,
    pub(super) kind: &'static str,
    what: String,
    /// What a second line may add: all of a command that has a description, a file's path, the folder of a search
    pub(super) more: String,
    /// The process of the claude a message goes to, when its address says only that
    pub(super) to: String,
    /// The command of a Bash call
    pub(super) command: Option<Command>,
}

impl Call {
    pub(super) fn read(name: &str, input: &Value) -> Call {
        let field = |k: &str| input[k].as_str().map(first).unwrap_or_default();
        let file = |k: &str| field(k).rsplit('/').next().unwrap_or("").to_string();
        let mut to = String::new();
        let (kind, what) = match name {
            "Bash" => match field("description") {
                d if d.is_empty() => ("Run", input["command"].as_str().map(command).unwrap_or_default()),
                d => ("Run", d),
            },
            "Read" => ("Read", file("file_path")),
            "Edit" => ("Edit", file("file_path")),
            "Write" => ("Write", file("file_path")),
            "NotebookEdit" => ("Edit", file("notebook_path")),
            "Grep" | "Glob" => ("Search", field("pattern")),
            "WebSearch" => ("Web", field("query")),
            "WebFetch" => ("Page", host(&field("url"))),
            "SendMessage" => {
                let who = addressee(&field("to"), &mut to);
                let says = input["message"].as_str().map(flat).unwrap_or_default();
                ("Message", format!("to {who}{}{says}", if says.is_empty() { "" } else { ": " }))
            }
            "Agent" | "Task" => ("Agent", field("description")),
            ASK => ("Ask", input["questions"][0]["question"].as_str().map(first).unwrap_or_default()),
            "Skill" => ("Skill", field("skill")),
            PLAN => ("Plan", plan(input["plan"].as_str().unwrap_or_default())),
            _ if name.starts_with("mcp__") => ("MCP", tool(name)),
            _ => ("Tool", tool(name)),
        };
        let more = match name {
            "Bash" if !field("description").is_empty() => input["command"].as_str().map(whole).unwrap_or_default(),
            "Read" | "Edit" | "Write" => field("file_path"),
            "NotebookEdit" => field("notebook_path"),
            "Grep" | "Glob" => field("path"),
            _ => String::new(),
        };
        let command = input["command"].as_str().filter(|_| name == "Bash").map(|c| Command {
            desc: cut(field("description")),
            line: cut(command(c)),
            whole: whole(c),
            ..Default::default()
        });
        // a call whose field is missing is named by its tool
        let what = if what.is_empty() { tool(name) } else { what };
        Call {
            name: name.into(),
            kind,
            what: cut(what),
            more,
            to,
            command,
        }
    }

    /// The text after the kind. How it ended stands first, as a narrow row cuts the end.
    pub(super) fn text(&self, end: End) -> String {
        let how = match end {
            End::Plain => "",
            End::Failed => "failed: ",
            End::Refused => "refused: ",
            End::Background => "in the background: ",
        };
        format!("{how}{}", self.what)
    }

    /// Whether it is a question to the user.
    pub(super) fn asks(&self) -> bool {
        self.name == ASK
    }
}

/// A kind and its text on one line.
pub(crate) fn line(kind: &str, text: &str) -> String {
    if kind.is_empty() { text.into() } else { format!("{kind}  {text}") }
}

/// One open ask of a pane that waits for you (#3477).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Wait {
    /// as `@panestate_ask` has it, `<agent>/<text>`
    pub(crate) ask: String,
    /// what it is for, where it is not the one that shows
    pub text: String,
    /// the board shows this one, with the words of the pane
    pub shown: bool,
}

impl Wait {
    /// Whether it waits for a yes ([`permit`]).
    pub fn permit(&self) -> bool {
        permit(&self.ask)
    }
}

/// The open asks of `asks`, `@panestate_ask`, the oldest first. The board shows the question or the plan of the main thread
/// while the transcript has it open (`own`), as the board takes its answer, else the oldest. `open` are the main thread's calls.
pub(super) fn waits(asks: &str, own: bool, open: &[Call]) -> Vec<Wait> {
    let mut all: Vec<&str> = asks.split('|').filter(|a| !a.is_empty()).collect();
    let main = |a: &&str| a.strip_prefix('/').is_some_and(|t| t == ASK || t == crate::ask::model::PLAN);
    let mut at = 0;
    if own {
        at = all.iter().position(main).unwrap_or(all.len());
        // the list is read at another moment than the transcript
        if at == all.len() {
            all.push("");
        }
    }
    let text = |a: &str| asked(open, a).unwrap_or_else(|| a.split_once('/').map_or("", |(_, t)| t).into());
    all.iter()
        .enumerate()
        .map(|(i, a)| Wait {
            ask: a.to_string(),
            text: text(a),
            shown: i == at,
        })
        .collect()
}

/// The one of `waits` that the board shows, as `@panestate_ask` has it.
pub(super) fn shown(waits: &[Wait]) -> &str {
    waits.iter().find(|w| w.shown).map_or("", |w| &w.ask)
}

/// What the user is asked for, when `ask`, of [`shown`], says the main thread waits for one of the `open`
/// calls. The hook names the tool and no id, so with two open calls of it nothing tells which one waits: `None`,
/// and the row keeps the hook's own text. A subagent's ask has the subagent before the `/`, and none of these calls is its.
pub(super) fn asked(open: &[Call], ask: &str) -> Option<String> {
    let tool = ask.strip_prefix('/')?.split(':').next()?;
    let mut of = open.iter().filter(|c| c.name == tool);
    let c = of.next()?;
    if of.next().is_some() {
        return None;
    }
    let to = match c.kind {
        "Plan" => return Some("a yes to its plan".into()),
        "Run" => "run:",
        "Edit" => "edit",
        "Write" => "write the file",
        "Read" => "read",
        "Search" => "search for",
        "Web" => "look on the web:",
        "Page" => "open the web page",
        "Message" => "write",
        "Agent" => "start a helper:",
        "Skill" => "use the skill",
        _ => "use",
    };
    Some(format!("to {to} {}", c.what))
}

/// Whether `ask`, of [`shown`], names a call that waits for a yes: any but a question's, whoever makes it.
pub(super) fn permit(ask: &str) -> bool {
    ask.split_once('/').is_some_and(|(_, tool)| tool != ASK)
}

/// `words`, those of a task as [`crate::behind::BEHIND`] has them, without the `cd` of a command that stands in their place.
/// A cut may leave no more than that.
pub(crate) fn past_cd(words: &str) -> String {
    if words.starts_with("cd ") { command(words) } else { words.into() }
}

/// The text of a message with the name of the agent that gets it.
pub(super) fn named(text: &str, name: &str) -> String {
    text.replacen(ANOTHER, name, 1)
}

/// A plan's first line, as its name.
pub(crate) fn plan(text: &str) -> String {
    first(text).trim_start_matches(['#', ' ']).to_string()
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
/// `export`, `exit`, comment or variable. A command of nothing else is its first line. The secrets go first, as the
/// sign of one may stand in a line that is skipped.
fn command(c: &str) -> String {
    let c = &redact_clean(c).0;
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
        let body = "a1B2".repeat(8);
        let key = format!("sk-ant-{body}");
        // a secret of more than one line, with the line that tells it above it
        let block = format!("this:\n-----BEGIN RSA PRIVATE KEY-----\n{body}\n{body}\n-----END RSA PRIVATE KEY-----");
        let under = format!("this\npassword:\n{body}");
        let f = std::env::temp_dir().join(format!("words-{}.jsonl", std::process::id()));
        for key in [&key, &block, &under] {
            for (name, input) in [
                (
                    "Bash",
                    json!({"command": format!("cd /x && curl -H 'x-api-key: {key}' https://x.dev")}),
                ),
                ("Bash", json!({"command": format!("# {}\nmake", key.replacen("this:\n", "", 1))})),
                ("Bash", json!({"command": "x", "description": format!("Log in with {key}")})),
                ("Grep", json!({"pattern": key})),
                ("SendMessage", json!({"to": "Cart", "message": format!("use {key}")})),
                (
                    "AskUserQuestion",
                    json!({"questions": [{"question": format!("Is {key} right?"), "header": "Key", "options": [
                        {"label": format!("Not {key}"), "description": ""},
                        {"label": "Yes", "description": ""},
                    ]}]}),
                ),
            ] {
                let said = json!({"type": "text", "text": format!("I use {key}")});
                let call = json!({"type": "tool_use", "id": "t1", "name": name, "input": input});
                let rows = [
                    json!({"type": "user", "version": "2.1.300", "message": {"content": format!("take {key}")}}),
                    json!({"type": "assistant", "message": {"content": [said, call]}}),
                ];
                std::fs::write(&f, rows.map(|r| format!("{r}\n")).concat()).unwrap();
                let path = f.to_str().unwrap();
                let fa = super::super::read_facts(path);
                let info = super::super::transcript::doing(&f).unwrap();
                let asked = fa.question.map(|q| format!("{} | {}", q.text, q.choices.join(" | ")));
                assert_eq!(asked.is_some(), name == ASK);
                // the same call once it runs in the background
                let result = json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "t1"}]},
                    "toolUseResult": {"backgroundTaskId": "b1"}});
                let mut to = std::fs::OpenOptions::new().append(true).open(&f).unwrap();
                std::io::Write::write_all(&mut to, format!("{result}\n").as_bytes()).unwrap();
                super::super::read_facts(path);
                let task = crate::behind::parse("shell 1 b1 ").remove(0);
                let task = super::super::fold::commands(path, "%1", &mut vec![task], 2);
                assert_eq!((fa.commands.len(), task.len()), if name == "Bash" { (1, 1) } else { (0, 0) });
                let runs = format!("{:?} {task:?}", fa.commands);
                assert!(!runs.contains("a1B2"), "{name}: {runs}");
                let board = format!("{} | {} | {} | {asked:?}", fa.call.unwrap().text(End::Plain), fa.said, fa.user);
                for shown in [&board, &info] {
                    assert!(
                        !shown.contains("a1B2") && (key.contains('\n') || shown.contains("[hidden]")),
                        "{name}: {shown}"
                    );
                }
            }
        }
        std::fs::remove_file(&f).unwrap();
        let split = whole(&format!("run it with --token\n{body}"));
        assert!(!split.contains("a1B2"), "{split}");
        let page = Call::read("WebFetch", &json!({"url": "https://me:pw@x.dev/a"})).text(End::Plain);
        assert!(!page.contains("pw"), "{page}");
    }
}
