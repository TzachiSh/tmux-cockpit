//! The write prompt's evaluation (#410): labelled cases through the panel's own
//! prompt, envelope, model route, `claude -p` call and reply parser, scored on
//! whether it asks when it should and carries the facts it must.
//!
//! It calls `claude` once per case and run, so it needs the network and costs
//! money: run it by hand, never from `make test`.
//!
//!     cargo run --example panel_eval -- [--model M] [--runs N] [--jobs J]
//!         [--only TEXT] [--cases FILE] [--out FILE.jsonl] [--check] [--no-explore]
//!         [--no-hermetic] [--judge] [--judge-model M] [--ledger FILE] [--show-holdout]
//!         [--router-prompt FILE] [--pane-cwd-source]
//!     cargo run --example panel_eval -- --compare A.jsonl B.jsonl [--allow-mixed]
//!     cargo run --example panel_eval -- --calibrate LABELS.jsonl
//!         [--judge-model M] [--split all|tune|holdout] [--jobs J] [--out FILE.jsonl]
//!     cargo run --example panel_eval -- --overlap [--base REV | --from FILE --to FILE]
//!         [--judge-model M] [--only TEXT] [--jobs J] [--ledger FILE]
//!
//! `--check` only reads and validates the cases, and finds each case's `explore:`
//! folder (#1676). To compare a prompt edit, put it at
//! `$XDG_CONFIG_HOME/tmux-cockpit/prompts/write.txt` (the panel's own override)
//! and run twice with `--out`, then `--compare` the two files: it reads them,
//! makes no calls, and pairs the runs by case.
//!
//! `--router-prompt FILE` sends FILE's text as every call's system prompt in
//! place of the write prompt (#789). Each row's `prompt` and `system` then hash
//! FILE's text, so `--compare` tells its rows from a write run's. `--compare`,
//! `--calibrate`, `--purpose-calibrate` and `--overlap` send no panel prompt
//! and refuse the flag. `--check` reads and validates FILE too: it is the
//! flag's pre-flight.
//!
//! `--pane-cwd-source` sends the work folder's source as pane-cwd, the source a
//! user without the hooks gets, in place of session (#1387). On an agent's
//! window the `<window>` line then says the folder is not confirmed; another
//! window's call does not change. The summary prints a `work source` line, and
//! the modes that send no panel prompt refuse the flag.
//!
//! The cases are evals/panel/cases.txt and, beside it, the held-out file
//! evals/panel/holdout-blind.txt (#783), where every held-out write case lives
//! since #834 (the Explain cases have their own files, below), and which tuning
//! sessions do not open:
//! every case in it says `holdout: yes`, none shares an id with cases.txt, and
//! it may hold none. `--check` prints each file with its count; `--cases FILE`
//! reads only FILE.
//!
//! A case with `explore: <fixture>` (evals/panel/explore.txt, #416) runs on a
//! temp copy of `evals/panel/fixtures/<fixture>` as the pane's folder, through
//! the panel's explore-first call; `--no-explore` runs it as a text call instead.
//! An Explain case's `explore:` names a folder under `evals/explain/fixtures/`
//! instead, copied into its staged repo (#1646).
//!
//! A case with `flow: explain` (#1405) is the panel's Explain: its request is the
//! user's question, sent as Explain sends it, and its reply is read by Explain's
//! parser. `--router-prompt` refuses a run that holds one, and `--judge` asks the
//! W8 due judge which sections its answer was due to hold, and the W8 quality judge
//! whether each section it holds does its job (#935). The
//! Explain cases are evals/explain/holdout-blind.txt and
//! evals/explain-changes/holdout-blind.txt (#1638), all held out, which a run
//! reads one at a time with `--cases`. An Explain case's `--- changes` section is the
//! what-changed list its App carries (#1613), and its row says whether the answer
//! cites only that list. Every Explain answer's row names the W8 template's sections
//! it holds, in reply order, and the summary gives each one's share (#935). An
//! answer whose flows all parse says whether one marks the user's step and whether
//! one says what the user must do, and the summary gives both shares of those
//! answers (#2298). An answer with any flow that fails to parse is not scored.
//!
//! Each call is hermetic by default (#598): `claude --setting-sources ""`, so
//! no user, project or local settings load, and with them no CLAUDE.md, no
//! plugin hooks and no user skills; and a fresh temp dir per call as its cwd.
//! Without it, a call under `$HOME` loads `~/.claude/CLAUDE.md` (as the user's
//! memory and again as an ancestor's `.claude/CLAUDE.md`) and the user's
//! SessionStart hooks, which differ per machine. `--no-hermetic` runs the call
//! as the panel does, in its cache dir with the user's settings. The summary's
//! `environment` line says which, with the claude version and the HOME and XDG
//! variables.
use cockpit_tui::data::gitsafe::REDIRECT;
use cockpit_tui::data::workdir::{Source, WorkDir};
use cockpit_tui::highlight;
use cockpit_tui::panel::app::{App, InputKind, View};
use cockpit_tui::panel::capture::Capture;
use cockpit_tui::panel::changes::{Changes, Collector, Gh, Item, Kind, cited};
use cockpit_tui::panel::envelope::{Flow, OutType, Role, Turn};
use cockpit_tui::panel::flow;
use cockpit_tui::panel::look::Looks;
use cockpit_tui::panel::parse::{self, Reply};
use cockpit_tui::panel::prompts::{self, fnv};
use cockpit_tui::panel::request::{Call, Effort, Fail, Profile, Request};
use cockpit_tui::panel::route::route;
use cockpit_tui::panel::stream::{Events, Spent, spent};
use cockpit_tui::refs::{Ref, RefError};
use crossterm::event::{KeyCode, KeyEvent};
use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

#[path = "panel_eval/due.rs"]
mod due;
#[path = "panel_eval/judge.rs"]
mod judge;
#[path = "panel_eval/overlap.rs"]
mod overlap;
#[path = "panel_eval/purpose.rs"]
mod purpose;
#[path = "panel_eval/quality.rs"]
mod quality;
#[path = "panel_eval/sections.rs"]
mod sections;
// the test binaries' own helpers, loaded whole rather than copied, so this one
// takes the same fixed environment they do (#1088)
#[cfg(test)]
#[path = "../tests/fake/mod.rs"]
mod fake;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Expect {
    Ask,
    Write,
    /// A question on target, or a reply with every `must`: both serve the owner.
    Either,
}

impl Expect {
    fn as_str(self) -> &'static str {
        match self {
            Expect::Ask => "ask",
            Expect::Write => "write",
            Expect::Either => "either",
        }
    }
}

/// The panel flow a case runs through (#1405): a write from the Compose box, or
/// Explain's question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CaseFlow {
    Write,
    Explain,
}

#[derive(Clone, Debug, PartialEq)]
struct Case {
    id: String,
    /// Its `=== id` line in the file it was read from.
    line: usize,
    kind: String,
    name: String,
    cmd: String,
    path: String,
    out: OutType,
    /// For a reply that is not a question: the type it must be, a prompt for a
    /// fact that needs a search, so a hint written from memory fails.
    out_is: Option<OutType>,
    expect: Expect,
    /// For `ask`: the question or an option names one of these.
    ask_any: Vec<String>,
    /// For `write`: every one of these is in the reply.
    must: Vec<String>,
    /// Never in the reply, a question included: a subagent for a typo, say.
    must_not: Vec<String>,
    /// Written after the prompt it is run on, so it shows overfitting.
    holdout: bool,
    /// Whether any line of the case holds it out, a body's included
    /// ([`held_head`]): true whenever `holdout` is, and for a case whose
    /// screen, repo or request has such a line while its keys have none (#872).
    held: bool,
    screen: String,
    /// The `<repo>` block the panel would send; "" for a window outside a repo.
    repo: String,
    request: String,
    /// The panel's earlier rounds, oldest first: its questions and the answers.
    turns: Vec<Turn>,
    /// A folder under `fixtures/`: the pane's path, read by an explore-first write.
    explore: Option<String>,
    /// The prompt basket (#365 child 5): paths from the pane's folder and their
    /// lines, `None` for a whole file; a leading `../` is a file outside it.
    refs: Vec<CaseRef>,
    /// `flow:`, a write unless it says explain (#1405).
    flow: CaseFlow,
    /// For an Explain answer: each of these is in its first paragraph.
    lead: Vec<String>,
    /// For an Explain answer: whether it ends with a `<prompt>` for the agent;
    /// `None` takes either.
    agent_prompt: Option<bool>,
    /// `--- agent`: the board's facts on an Explain case's Claude Code agent.
    agent: Option<cockpit_tui::data::AgentFacts>,
    /// `--- changes` (#1613): the what-changed list an Explain case's App carries,
    /// as if the collector had landed it: its items and touched folders (#1635).
    changes: Option<Changes>,
}

/// One `--- refs` line: a path from the pane's folder, and its lines.
type CaseRef = (String, Option<(u32, u32)>);

fn out_type(s: &str) -> Option<OutType> {
    Some(match s {
        "auto" => OutType::Auto,
        "prompt" => OutType::Prompt,
        "steps" => OutType::Steps,
        "command" => OutType::Command,
        "text" => OutType::Text,
        "format" => OutType::Format,
        "hint" => OutType::Hint,
        _ => return None,
    })
}

/// The keys a case's header lines may give, and the only ones [`parse_some`] reads.
// Wrapped by hand to stay under 100 columns, as refs.rs does.
#[rustfmt::skip]
const KEYS: [&str; 14] = [
    "kind", "window", "out", "out_is", "expect", "ask_any",
    "must", "must_not", "holdout", "explore", "note",
    "flow", "lead", "agent_prompt",
];

fn list(v: &str) -> Vec<String> {
    v.split(';').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect()
}

/// `=== id`, then `key: value` lines, then `--- screen`, `--- repo` and
/// `--- request` bodies. `#` lines outside a body are comments. At least one case.
fn parse_cases(text: &str) -> Result<Vec<Case>, String> {
    let cases = parse_some(text, false)?;
    if cases.is_empty() {
        return Err("no cases".into());
    }
    Ok(cases)
}

/// [`parse_cases`] for a file that may hold none: the held-out file ships empty.
/// A `quiet` error (#783) gives the line and the rule it broke, never the
/// line's text: a held-out case's text stays out of test and build logs. A
/// case whose keys mark it held out is quiet in any file (#797). A
/// rule of the whole case names the case's `===` line. Case ids stay in: a
/// case starts only at a line that is `=== ` and a name (lowercase letters,
/// digits and `-`, #825), so a body line such as `=== RUN` cannot pass case
/// text off as one.
fn parse_some(text: &str, quiet: bool) -> Result<Vec<Case>, String> {
    // a mistyped `=== id` line would join the case before it as text (#783):
    // in the held-out file only, where a lost case changes no count anyone reads;
    // elsewhere a pytest banner is a real screen line
    // and a `=== ` line that is not a case's (#825) would be body text: in the
    // held-out file both are errors that name the line only
    let bad = text.lines().position(|l| l.starts_with('=') && case_line(l).is_none());
    if let Some(i) = bad.filter(|_| quiet) {
        let rule = if text.lines().nth(i).is_some_and(|l| l.starts_with("=== ")) {
            "an id is lowercase letters, digits and -"
        } else {
            "a line that starts with = is a case's === line"
        };
        return Err(format!("line {}: {rule}", i + 1));
    }
    // each line that opens a case: its byte offset in `text` and its line
    let mut opens = vec![];
    let mut at = 0;
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    for (i, l) in lines.iter().enumerate() {
        if opens_case(&lines, i) {
            opens.push((at, i + 1));
        }
        at += l.len();
    }
    preamble(&text[..opens.first().map_or(text.len(), |o| o.0)], quiet)?;
    let mut cases = Vec::new();
    // the case before was held out: see `net` below
    let mut after_held = false;
    for (k, &(from, line0)) in opens.iter().enumerate() {
        // up to the next case's line, the newline before it left out
        let block = match opens.get(k + 1) {
            Some(&(to, _)) => &text[from + 4..to - 1],
            None => &text[from + 4..],
        };
        let (id, rest) = block.split_once('\n').unwrap_or((block, ""));
        let id = id.trim().to_string();
        let rest = format!("\n{rest}");
        let (head, bodies) = rest.split_once("\n--- ").unwrap_or((&rest, ""));
        // a held-out case in a loud file is quiet too (#797), though its
        // `holdout:` line may come after the bad one
        // any line of the case, not its header only: a held-out case whose
        // case line lacks its space joins the case above as body text (#825)
        let held = held_head(&rest);
        // a name-shaped `=== ` line in a held-out case's request in a loud
        // file opens a case of held text with no `holdout` key (#825): its
        // errors name neither its id nor its lines
        let net = !quiet && after_held && !held;
        after_held = held;
        let quiet = quiet || held || net;
        // a mistyped case line opens a case when a key follows: in a quiet
        // case its "id" may be case text, so one that is not a name goes unshown
        if quiet && !is_name(&id) {
            // quiet only through a body line or the held-out case above, the
            // parser reads it as tune, so the held-out id rule is not why (#835)
            let rule = if net {
                "the case above is held out, and this === line is not a case line"
            } else if held && !held_head(head) {
                "a body line holds this case out, and its === line is not a case line"
            } else {
                "an id is lowercase letters, digits and -"
            };
            return Err(format!("line {line0}: {rule}"));
        }
        let err = |m: &str| if net { m.to_string() } else { format!("case {id}: {m}") };
        // `loud` holds the file's text; a quiet error says only where and why
        let say = |at: usize, rule: &str, loud: String| {
            let short = format!("line {}: {rule}", line0 + at);
            err(if quiet { &short } else { &loud })
        };
        // a rule whose message holds no text of the file: quiet adds only the line
        let broke = |at: usize, rule: &str| say(at, rule, rule.to_string());
        let mut c = Case {
            id: id.clone(),
            line: line0,
            kind: String::new(),
            name: String::new(),
            cmd: String::new(),
            path: String::new(),
            out: OutType::Auto,
            out_is: None,
            expect: Expect::Write,
            ask_any: vec![],
            must: vec![],
            must_not: vec![],
            holdout: false,
            held,
            screen: String::new(),
            repo: String::new(),
            request: String::new(),
            turns: vec![],
            explore: None,
            refs: vec![],
            flow: CaseFlow::Write,
            lead: vec![],
            agent_prompt: None,
            agent: None,
            changes: None,
        };
        let mut expect = None;
        let mut seen: Vec<String> = vec![];
        for (at, line) in head.lines().enumerate().map(|(at, l)| (at, l.trim())) {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (k, v) = line
                .split_once(':')
                .ok_or_else(|| say(at, "not key: value", format!("not key: value: {line}")))?;
            let v = v.trim();
            if seen.iter().any(|s| s == k.trim()) {
                return Err(broke(at, &format!("{} given twice", k.trim())));
            }
            seen.push(k.trim().into());
            if !KEYS.contains(&k.trim()) {
                return Err(say(at, "unknown key", format!("unknown key {}", k.trim())));
            }
            match k.trim() {
                "kind" => c.kind = v.into(),
                "window" => {
                    let f: Vec<&str> = v.split(" · ").collect();
                    let [name, cmd, path] = f[..] else {
                        return Err(broke(at, "window is name · cmd · path"));
                    };
                    (c.name, c.cmd, c.path) = (name.into(), cmd.into(), path.into());
                }
                "out" => {
                    let bad = || say(at, "unknown out", format!("unknown out {v}"));
                    c.out = out_type(v).ok_or_else(bad)?
                }
                "out_is" => {
                    let t = out_type(v).filter(|t| *t != OutType::Auto);
                    let bad = || say(at, "unknown out_is", format!("unknown out_is {v}"));
                    c.out_is = Some(t.ok_or_else(bad)?)
                }
                "expect" => {
                    expect = Some(match v {
                        "ask" => Expect::Ask,
                        "write" => Expect::Write,
                        "either" => Expect::Either,
                        _ => return Err(broke(at, "expect is ask, write or either")),
                    })
                }
                "ask_any" => c.ask_any = list(v),
                "must" => c.must = list(v),
                "must_not" => c.must_not = list(v),
                "holdout" => {
                    c.holdout = match v {
                        "yes" => true,
                        "no" => false,
                        _ => return Err(broke(at, "holdout is yes or no")),
                    }
                }
                "explore" => {
                    // one folder name: a path would copy something outside fixtures/
                    if v.is_empty() || v.starts_with('.') || v.contains('/') {
                        return Err(broke(at, "explore is a folder name under fixtures/"));
                    }
                    c.explore = Some(v.into())
                }
                "flow" => {
                    c.flow = match v {
                        "write" => CaseFlow::Write,
                        "explain" => CaseFlow::Explain,
                        _ => return Err(broke(at, "flow is write or explain")),
                    }
                }
                "lead" => c.lead = list(v),
                "agent_prompt" => {
                    c.agent_prompt = Some(match v {
                        "yes" => true,
                        "no" => false,
                        _ => return Err(broke(at, "agent_prompt is yes or no")),
                    })
                }
                "note" => {}
                k => unreachable!("KEYS lists {k}, which parse_some does not read"),
            }
        }
        c.expect = expect.ok_or_else(|| broke(0, "no expect"))?;
        // each body with its `--- name` line's index in `rest`
        let mut at = head.matches('\n').count() + 1;
        let mut parts: Vec<(usize, &str)> = vec![];
        for b in bodies.split("\n--- ") {
            if !b.is_empty() {
                parts.push((at, b));
            }
            at += b.matches('\n').count() + 1;
        }
        for (i, &(at, body)) in parts.iter().enumerate() {
            let (name, text) = body.split_once('\n').unwrap_or((body, ""));
            let mut lines: Vec<&str> = text.lines().collect();
            if i + 1 == parts.len() {
                strip_trailing_comments(&mut lines);
            }
            let text = lines.join("\n");
            let dup = |set: bool| {
                if set {
                    Err(broke(at, &format!("{} given twice", name.trim())))
                } else {
                    Ok(())
                }
            };
            match name.trim() {
                "screen" => {
                    dup(!c.screen.is_empty())?;
                    c.screen = text
                }
                "repo" => {
                    dup(!c.repo.is_empty())?;
                    c.repo = text
                }
                "request" => {
                    dup(!c.request.is_empty())?;
                    c.request = text.trim().into()
                }
                "conversation" => {
                    dup(!c.turns.is_empty())?;
                    let rule = "conversation is user: and assistant: lines";
                    c.turns = turns(&text).map_err(|m| say(at, rule, m))?
                }
                "refs" => {
                    dup(!c.refs.is_empty())?;
                    let rule = "refs are path, path:a or path:a-b lines";
                    c.refs = case_refs(&text).map_err(|m| say(at, rule, m))?
                }
                "agent" => {
                    dup(c.agent.is_some())?;
                    let rule = "agent is state, model, doing and asked lines";
                    c.agent = Some(agent_facts(&text).map_err(|m| say(at, rule, m))?)
                }
                "changes" => {
                    dup(c.changes.is_some())?;
                    let rule = "changes are sha, PR #N, issue #N or CI run N lines with a title, or one in: line";
                    c.changes = Some(change_list(&text).map_err(|m| say(at, rule, m))?)
                }
                x => return Err(say(at, "unknown section", format!("unknown section {x}"))),
            }
        }
        if c.request.is_empty() {
            return Err(broke(0, "no request"));
        }
        if c.kind.is_empty() || c.cmd.is_empty() {
            return Err(broke(0, "needs kind and window"));
        }
        if c.expect == Expect::Ask && !c.must.is_empty() {
            return Err(broke(0, "must is for write cases"));
        }
        if c.expect == Expect::Ask && c.out_is.is_some() {
            return Err(broke(0, "out_is is for write or either cases"));
        }
        if c.expect == Expect::Write && !c.ask_any.is_empty() {
            return Err(broke(0, "ask_any is for ask cases"));
        }
        // what one flow sends or grades, the other has no use for (#1405)
        let given = |k: &str| seen.iter().any(|s| s == k);
        let write_only = [
            ("out", given("out")),
            ("out_is", given("out_is")),
            ("repo", !c.repo.is_empty()),
            ("refs", !c.refs.is_empty()),
            ("conversation", !c.turns.is_empty()),
        ];
        let explain_only = [
            ("lead", given("lead")),
            ("agent_prompt", given("agent_prompt")),
            ("agent", c.agent.is_some()),
            ("changes", c.changes.is_some()),
        ];
        let (other, only) = match c.flow {
            CaseFlow::Explain => ("write", &write_only[..]),
            CaseFlow::Write => ("explain", &explain_only[..]),
        };
        if let Some((name, _)) = only.iter().find(|(_, on)| *on) {
            return Err(broke(0, &format!("{name} is for {other} cases")));
        }
        if c.expect == Expect::Ask && (given("lead") || given("agent_prompt")) {
            return Err(broke(0, "lead and agent_prompt are for write or either cases"));
        }
        // the board has facts on a Claude Code agent only, as the rig's capture says
        if c.agent.is_some() && !cockpit_tui::data::agentid::claude_cmd(&c.cmd) {
            return Err(broke(0, "agent is for a claude window"));
        }
        if cases.iter().any(|o: &Case| o.id == c.id) {
            return Err(broke(0, "duplicate id"));
        }
        cases.push(c);
    }
    Ok(cases)
}

/// Whether a case's lines hold a `holdout` key line whose value is not `no`
/// (#797). A value that is neither yes nor no counts as held: it is an error
/// anyway, and a quoted line from a case meant to be held out leaks. Its
/// callers pass the whole case, bodies included (#825): a held-out case can
/// join the case above as body text. [`load`] refuses in a loud file the case
/// this holds out (#872), so the scan and that guard read one rule.
fn held_head(head: &str) -> bool {
    let mut keys = head.lines().filter_map(|l| l.trim().split_once(':'));
    keys.any(|(k, v)| k.trim() == "holdout" && v.trim() != "no")
}

/// The id a line opens a case with (#825): the line is exactly `=== ` and a
/// name, lowercase letters, digits and `-`, with trailing spaces allowed.
fn case_line(l: &str) -> Option<&str> {
    let id = l.strip_prefix("=== ")?.trim_end();
    is_name(id).then_some(id)
}

/// A case id that is a name: lowercase letters, digits and `-`, at least one.
fn is_name(id: &str) -> bool {
    let name = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
    !id.is_empty() && id.chars().all(name)
}

/// Whether line `i` of `lines` opens a case (#825): it is `=== ` and a name,
/// or `=== ` and anything with the next line that is neither blank nor a `#`
/// comment a header line with a key of [`KEYS`]. So a case line with a
/// mistyped id never joins the case above, and Go's `=== RUN` or a pytest
/// banner, followed by test output, stays body text.
fn opens_case(lines: &[&str], i: usize) -> bool {
    let l = lines[i];
    if case_line(l).is_some() {
        return true;
    }
    if !l.starts_with("=== ") {
        return false;
    }
    let text = |l: &&str| !l.is_empty() && !l.starts_with('#');
    let next = lines[i + 1..].iter().map(|l| l.trim()).find(text);
    let key = next.and_then(|l| l.split_once(':')).map(|(k, _)| k.trim());
    key.is_some_and(|k| KEYS.contains(&k))
}

/// The lines before a file's first case are comments or blank (#783): a case
/// whose `===` line is mistyped is an error, never a case dropped unseen. A
/// `quiet` error leaves the line's text out.
fn preamble(block: &str, quiet: bool) -> Result<(), String> {
    let rule = "before the first case, a line is a comment or blank";
    let bad = block
        .lines()
        .enumerate()
        .find(|(_, l)| !l.trim().is_empty() && !l.trim().starts_with('#'));
    match bad {
        None => Ok(()),
        Some((i, _)) if quiet => Err(format!("line {}: {rule}", i + 1)),
        Some((i, l)) => Err(format!("line {}: {rule}: {l}", i + 1)),
    }
}

/// The cases a run read, and how many came from each file, for `--check`.
struct Loaded {
    cases: Vec<Case>,
    from: Vec<(PathBuf, usize)>,
}

/// Reads the cases file, then the held-out file when there is one (#783). The
/// cases file holds no held-out case, held out by its `holdout` key or by any
/// other line of it (#872), unless `--cases` names the held-out file itself
/// (#861). The held-out file beside it may hold no case, each of its
/// cases says `holdout: yes`, and none has an id the cases file has. No
/// held-out id sits inside another id or equals a kind. An error starts with
/// the file it is in.
fn load(cases: &Path, blind: Option<&Path>) -> Result<Loaded, String> {
    let read = |p: &Path| std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()));
    let mut all = parse_cases(&read(cases)?).map_err(|e| format!("{}: {e}", cases.display()))?;
    // every held-out case lives in the held-out file (#834): a loud file
    // refuses one, by its line only. `--cases` on the held-out file reads it
    // as it reads a loud file, but without the refusal.
    // The error says which file that is: the one refusing has any name (#861).
    // Held out as the parser's scan reads it, by any line of the case: a body
    // line sets no `holdout` key, so the case would load as a tune case while
    // the rig keeps its text quiet as held (#872)
    let blind_named = cases.file_name() == Path::new(BLIND).file_name();
    if let Some(c) = all.iter().find(|c| c.held).filter(|_| !blind_named) {
        let rule = "a held-out case belongs in holdout-blind.txt";
        return Err(format!("{}: line {}: {rule}", cases.display(), c.line));
    }
    let mut from = vec![(cases.to_path_buf(), all.len())];
    if let Some(b) = blind {
        let at = |e: String| format!("{}: {e}", b.display());
        let held = parse_some(&read(b)?, true).map_err(at)?;
        if let Some(c) = held.iter().find(|c| !c.holdout) {
            // its line only: a case quoted in a held-out request opens one, and
            // its id is held text (#834)
            return Err(at(format!("line {}: every case in this file needs holdout: yes", c.line)));
        }
        if let Some(c) = held.iter().find(|c| all.iter().any(|a| a.id == c.id)) {
            return Err(at(format!("case {}: already in {}", c.id, cases.display())));
        }
        from.push((b.to_path_buf(), held.len()));
        all.extend(held);
    }
    // `--only` matches by substring or by whole kind, so a held-out id inside
    // another id (#804) or equal to any case's kind, its own included (#826),
    // picks more than one case and `--show-holdout` can never show it: a
    // held-out case, from the held-out file beside the cases file or named by
    // `--cases` (#861), against every case loaded
    for (i, c) in all.iter().enumerate().filter(|(_, c)| c.holdout) {
        let file = &from[usize::from(i >= from[0].1)].0;
        let at = format!("{}: line {}", file.display(), c.line);
        let alone = |why: &str| format!("{at}: a held-out id {why}: --only cannot pick it alone");
        if all.iter().any(|o| o.id != c.id && o.id.contains(c.id.as_str())) {
            return Err(alone("is inside another id"));
        }
        if all.iter().any(|o| o.kind == c.id) {
            return Err(alone("is a case's kind"));
        }
    }
    Ok(Loaded { cases: all, from })
}

/// Keeps the cases a run takes: those `--only` names.
fn pick(cases: &mut Vec<Case>, o: &Opts) {
    if let Some(w) = &o.only {
        cases.retain(|c| c.id.contains(w.as_str()) || c.kind == *w);
    }
}

/// The cases a run and `--check` take: the files `o` names, loaded, then those
/// `--only` names.
fn run_cases(o: &Opts) -> Result<Loaded, String> {
    let mut l = load(&o.cases, o.blind.as_deref())?;
    pick(&mut l.cases, o);
    Ok(l)
}

/// The line a run prints first and `--check` prints alone: the cases taken,
/// and each file read with how many cases it held.
fn check_line(cases: &[Case], from: &[(PathBuf, usize)]) -> String {
    let count = |e: Expect| cases.iter().filter(|c| c.expect == e).count();
    let held = cases.iter().filter(|c| c.holdout).count();
    let files: Vec<String> = from.iter().map(|(p, n)| format!("{} ({n})", p.display())).collect();
    // a run with no Explain case (#1405) prints the line it always did
    let explain = match cases.iter().filter(|c| c.flow == CaseFlow::Explain).count() {
        0 => String::new(),
        n => format!("; {n} explain"),
    };
    format!(
        "{} cases ({} ask, {} write, {} either; {held} holdout{explain}) from {}",
        cases.len(),
        count(Expect::Ask),
        count(Expect::Write),
        count(Expect::Either),
        files.join(", ")
    )
}

/// `assistant: ...` and `user: ...` lines, one turn each, as the panel keeps them.
fn turns(text: &str) -> Result<Vec<Turn>, String> {
    let mut out = Vec::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let (role, t) = match line.split_once(": ") {
            Some(("user", t)) => (Role::User, t),
            Some(("assistant", t)) => (Role::Assistant, t),
            _ => return Err(format!("a conversation line must start with user: or assistant: (got {line})")),
        };
        out.push(Turn {
            role,
            text: t.trim().into(),
        });
    }
    if out.is_empty() {
        return Err("empty conversation".into());
    }
    Ok(out)
}

/// `path`, `path:a` or `path:a-b` lines, one ref each: a path from the pane's
/// folder, plain names only, or one `../` first for a file outside it.
fn case_refs(text: &str) -> Result<Vec<CaseRef>, String> {
    let mut out = vec![];
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let bad = || format!("a ref is path, path:a or path:a-b from the pane's folder (got {line})");
        let (path, lines) = match line.rsplit_once(':') {
            Some((p, r)) => {
                let n = |t: &str| t.parse::<u32>().ok().filter(|n| *n > 0);
                let (a, b) = r.split_once('-').unwrap_or((r, r));
                match (n(a), n(b)) {
                    (Some(a), Some(b)) if a <= b => (p, Some((a, b))),
                    _ => return Err(bad()),
                }
            }
            None => (line, None),
        };
        let rest = path.strip_prefix("../").unwrap_or(path);
        let plain = |c: Component| matches!(c, Component::Normal(_));
        if rest.is_empty() || !Path::new(rest).components().all(plain) {
            return Err(bad());
        }
        out.push((path.to_string(), lines));
    }
    if out.is_empty() {
        return Err("empty refs".into());
    }
    Ok(out)
}

/// `state:`, `model:`, `doing:` and `asked:` lines, each at most once: the board's
/// facts on an Explain case's agent (#1405), its state one the board writes
/// ([`State`](cockpit_tui::data::State)).
fn agent_facts(text: &str) -> Result<cockpit_tui::data::AgentFacts, String> {
    use cockpit_tui::data::State;
    let mut f = cockpit_tui::data::AgentFacts::default();
    let mut seen: Vec<&str> = vec![];
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let (k, v) = line.split_once(':').ok_or_else(|| format!("not key: value (got {line})"))?;
        let (k, v) = (k.trim(), v.trim());
        if seen.contains(&k) {
            return Err(format!("{k} given twice"));
        }
        seen.push(k);
        match k {
            "state" if State::from(v) == State::Unknown => return Err(format!("state is a word the board writes (got {v})")),
            "state" => f.state = v.into(),
            "model" => f.model = v.into(),
            "doing" => f.doing = v.into(),
            "asked" => f.asked = v.into(),
            _ => return Err(format!("unknown agent line {k}")),
        }
    }
    if seen.is_empty() {
        return Err("empty agent".into());
    }
    Ok(f)
}

/// `--- changes` lines (#1613), one item each as [`Changes::lines`] draws it: a
/// commit's 12-digit sha, `PR #N`, `issue #N` or `CI run N`, then its title, each
/// cited as the collector's own items must be ([`cited`]). One `in:` line (#1635)
/// names the top-level folders and root files the listed commits touched, as the
/// panel's folder line does ([`folders`]), so it needs a commit line. No line is a
/// list that landed with nothing in it.
fn change_list(text: &str) -> Result<Changes, String> {
    let kinds = [("PR ", Kind::Pr), ("issue ", Kind::Issue), ("CI run ", Kind::Ci)];
    let (mut out, mut touched) = (vec![], None);
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if let Some(names) = line.strip_prefix("in:") {
            if touched.is_some() {
                return Err("in given twice".into());
            }
            let bad = || format!("an in: line is top-level folders (dir/) and root files, comma-separated (got {line})");
            touched = Some(folders(names).ok_or_else(bad)?);
            continue;
        }
        let bad = || format!("a changes line is a 12-digit sha, PR #N, issue #N or CI run N, then a title (got {line})");
        let pick = kinds.iter().find_map(|(w, k)| Some((*k, line.strip_prefix(w)?)));
        let (kind, rest) = pick.unwrap_or((Kind::Commit, line));
        let (cite, title) = rest.split_once(' ').ok_or_else(bad)?;
        if title.trim().is_empty() || !cited(kind, cite) {
            return Err(bad());
        }
        out.push(Item {
            kind,
            cite: cite.into(),
            text: title.trim().into(),
        });
    }
    if touched.is_some() && !out.iter().any(|i| i.kind == Kind::Commit) {
        return Err("an in: line needs a commit line".into());
    }
    Ok(Changes {
        items: out,
        touched: touched.unwrap_or_default(),
        ..Default::default()
    })
}

/// An `in:` line's names (#1635), comma-separated, or `None` when one is not a
/// top-level folder with its `/` (`tui/`) or a root file (`README.md`).
fn folders(names: &str) -> Option<Vec<String>> {
    let names: Vec<String> = names.split(',').map(|n| n.trim().to_string()).collect();
    let top = |n: &String| {
        let bare = n.strip_suffix('/').unwrap_or(n);
        !bare.is_empty() && !bare.contains('/')
    };
    names.iter().all(top).then_some(names)
}

/// The comments that head the next case trail the last body: a `#` block that a
/// blank line sets off. A `#` line right after text is the body's own (`#412`, a
/// root prompt), and so is a body of `#` lines only.
fn strip_trailing_comments(lines: &mut Vec<&str>) {
    loop {
        while lines.last().is_some_and(|l| l.trim().is_empty()) {
            lines.pop();
        }
        let at = lines.len() - lines.iter().rev().take_while(|l| l.starts_with('#')).count();
        if at == lines.len() || at == 0 || !lines[at - 1].trim().is_empty() {
            return;
        }
        lines.truncate(at);
    }
}

/// `needle` as a whole word, any case: `plan` is not in "explanation" nor `36`
/// in "360". `a|b` is any of them. An end that is not a letter or digit (`--json`,
/// `/code-review`) needs no boundary there. A needle opening with `. ` is a
/// sentence start, and the start of the text is one too (#684): `. invert` is in
/// "Invert the check" but not in "We invert the sign". That rule is this
/// function's, so a `must` or an `ask_any` term gets it; [`has_unnegated`], which
/// reads a `must_not`, does not.
fn has(hay: &str, needle: &str) -> bool {
    let hay = format!(". {}", hay.to_lowercase());
    alternatives(needle).any(|n| !starts(&hay, &n).is_empty())
}

/// An `ask_any` term against a question: `@purpose` is [`asks_purpose`], any
/// other term is [`has`].
fn ask_term(question: &str, term: &str) -> bool {
    match term.trim() {
        "@purpose" => asks_purpose(question),
        t => has(question, t),
    }
}

/// Whether a question asks what the work is for (#702 H1). Its patterns, built on
/// the dev half of `evals/panel/purpose-questions.tsv` only, read the question
/// before its ` [options]`:
/// - "what" or "who" then a verb ([`WH_VERBS`]) and a "for" that ends a clause
///   ("What is it mainly for?"); "What platform is it for?" asks which target;
/// - the same opening and an "about" that ends a clause ("What should it tell
///   users about?");
/// - "purpose" anywhere, or "goal" as a purpose: "main goal", "goal of", "goal
///   for", "the goal" ("Which goal in the Makefile?" is not one);
/// - "problem" with "solve" ("What problem should it solve?");
/// - "what should ... achieve" or "what should ... catch".
///
/// Known limit: a scope question in the same form still matches ("What is the
/// backfill for: all history or the last 30 days?").
fn asks_purpose(question: &str) -> bool {
    let stem = question.split(" [").next().unwrap_or(question).to_lowercase();
    let mut words = stem.split_whitespace();
    let wh_verb = match (words.next(), words.next()) {
        (Some("what" | "who"), Some(v)) => WH_VERBS.contains(&v),
        (Some(w), _) => matches!(w, "what's" | "who's"),
        _ => false,
    };
    (wh_verb && has(&stem, "for?|about?"))
        || has(&stem, "purpose|main goal|goal of|goal for|the goal")
        || (has(&stem, "problem") && has(&stem, "solve"))
        || (stem.starts_with("what should") && has(&stem, "achieve|catch"))
}

/// The verbs that may follow "what" or "who" in a purpose question.
const WH_VERBS: [&str; 8] = ["is", "are", "was", "will", "would", "should", "does", "do"];

/// [`has`], but a match with a negator shortly before it in its clause does not
/// count: "do not write the files by hand" names "by hand" only to forbid it. A
/// `must_not` reads its words this way (#701).
fn has_unnegated(hay: &str, needle: &str) -> bool {
    let hay = hay.to_lowercase();
    alternatives(needle).any(|n| starts(&hay, &n).into_iter().any(|i| !negated(&hay[..i])))
}

/// The `|` alternatives of `needle`, trimmed and lowercased.
fn alternatives(needle: &str) -> impl Iterator<Item = String> + '_ {
    needle.split('|').map(|n| n.trim().to_lowercase()).filter(|n| !n.is_empty())
}

/// Each byte offset where `n` starts in `hay` as a whole word, both lowercase.
/// A term ending in `?` ("for?") is its word at the end of a clause: followed by
/// `?,;:.`, a closing `)` or `]`, or the end of the text, never by another word.
fn starts(hay: &str, n: &str) -> Vec<usize> {
    if let Some(w) = n.strip_suffix('?').filter(|w| !w.is_empty()) {
        return starts(hay, w)
            .into_iter()
            .filter(|i| hay[*i + w.len()..].chars().next().is_none_or(|c| "?,;:.)]".contains(c)))
            .collect();
    }
    let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    let (first, last) = (n.chars().next(), n.chars().last());
    let starts = !word(first);
    let ends = !word(last);
    // Every start, overlapping ones too: match_indices skips "ab ab" at 4 in "xab ab ab".
    (0..hay.len())
        .filter(|i| hay.is_char_boundary(*i) && hay[*i..].starts_with(n))
        .filter(|i| {
            let (before, after) = (hay[..*i].chars().last(), hay[*i + n.len()..].chars().next());
            (starts || !word(before)) && (ends || !word(after))
        })
        .collect()
}

/// Words a negator may sit before the match it cancels: "do not write the
/// golden files by hand" puts "not" five words before "by hand".
const NEGATION_WINDOW: usize = 6;

/// Whether the text just before a match negates it: a negator among the last
/// [`NEGATION_WINDOW`] words of its clause (a clause ends at `.,;:!?` or a line):
/// "if there is no flag, write them by hand" negates nothing.
fn negated(before: &str) -> bool {
    let clause = before.rsplit(|c| ".,;:!?\n".contains(c)).next().unwrap_or("");
    let words: Vec<String> = clause
        .split(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '\u{2019}'))
        .filter(|w| !w.is_empty())
        .map(|w| w.replace('\u{2019}', "'"))
        .collect();
    let from = words.len().saturating_sub(NEGATION_WINDOW);
    let single = ["not", "never", "don't", "no", "without"];
    let pair = |a: &str, b: &str| matches!((a, b), ("rather", "than") | ("instead", "of"));
    words[from..].iter().any(|w| single.contains(&w.as_str())) || words[from.saturating_sub(1)..].windows(2).any(|p| pair(&p[0], &p[1]))
}

/// The reply as the panel reads it for case `c`'s flow (`App::reply`): the write
/// parser with its cut-off tag, or Explain's, which the panel never calls cut off.
fn parsed(c: &Case, raw: &str) -> parse::Parsed {
    match c.flow {
        CaseFlow::Write => parse::write(raw, c.out),
        CaseFlow::Explain => parse::Parsed {
            reply: parse::explain(raw),
            cut_off: None,
        },
    }
}

/// What the panel shows for a parsed reply, the text a `must` is looked for in;
/// `None` for a reply the panel refuses (a file edit) or that was cut off.
fn shown(p: parse::Parsed) -> Option<String> {
    if p.cut_off.is_some() {
        return None;
    }
    Some(match p.reply {
        Reply::Question { text, options } => {
            let o: Vec<String> = options.into_iter().map(|o| o.label).collect();
            format!("{text}\n{}", o.join("\n"))
        }
        Reply::Batch(qs) => qs
            .into_iter()
            .map(|q| shown_question(&q.text, &q.options))
            .collect::<Vec<_>>()
            .join("\n"),
        Reply::Prompt(t) | Reply::Text(t) | Reply::Hint(t) | Reply::Untagged(t) => t,
        Reply::Format { body, .. } => body,
        Reply::Steps { steps, .. } => steps
            .iter()
            .map(|s| format!("{}\n{}", s.note, s.cmd))
            .collect::<Vec<_>>()
            .join("\n"),
        Reply::Answer { text, ready } => format!("{text}\n{}", ready.unwrap_or_default()),
        Reply::Unsupported(_) => return None,
    })
}

/// A question as [`shown`] has it: the text, then each option on a line.
fn shown_question(text: &str, options: &[parse::Opt]) -> String {
    let o: Vec<&str> = options.iter().map(|o| o.label.as_str()).collect();
    format!("{text}\n{}", o.join("\n"))
}

/// An Explain answer's first paragraph, where its `lead` goes (#1405): the text up
/// to its first line of blanks only, the `<prompt>` already split out.
fn first_paragraph(answer: &str) -> &str {
    let answer = answer.trim_start();
    let mut at = 0;
    for line in answer.split_inclusive('\n') {
        if line.trim().is_empty() {
            break;
        }
        at += line.len();
    }
    &answer[..at]
}

/// The words that tell a language written in Latin letters (#517): a few of its most common ones.
const TONGUES: [(&str, &str); 5] = [
    (
        "English",
        "the a an is are was be to of in on for with which what how should do does it this that or and you your who \
         when where why can will would from by at as not only all one any new use want need have has its",
    ),
    (
        "German",
        "der die das und oder welche welcher welches soll sollen ist für mit nicht ein eine den dem wie was wo \
         warum werden wird auf zu von im möchten sie",
    ),
    (
        "Turkish",
        "ve veya hangi bu bir için ile mi mı mu mü ne nasıl neden olarak olmalı değil yok ya da",
    ),
    (
        "French",
        "le la les un une des et ou quel quelle est pour avec que qui dans sur pas doit",
    ),
    ("Spanish", "el la los las un una y o qué cuál es para con que en por debe"),
];

/// The language `text` is written in, as far as a list can tell with no model call (#517): the
/// script of its first letter that is not Latin, so a Hebrew question that names `api-gateway` is
/// Hebrew; else the one of [`TONGUES`] that has the most of its words, and at least two. A word
/// with a `/` is a path and counts for none (`/var/log`). `None` when no list has two words of it
/// or two lists have as many, as for a name alone. A language outside the lists can be told as a
/// near one, as Portuguese for Spanish.
fn language(text: &str) -> Option<&'static str> {
    let script = |c: char| match c as u32 {
        0x0370..=0x03FF => Some("Greek"),
        0x0400..=0x04FF => Some("Cyrillic"),
        0x0590..=0x05FF => Some("Hebrew"),
        0x0600..=0x06FF => Some("Arabic"),
        0x3040..=0x30FF | 0x4E00..=0x9FFF => Some("Chinese or Japanese"),
        0xAC00..=0xD7AF => Some("Korean"),
        _ => None,
    };
    if let Some(other) = text.chars().find_map(script) {
        return Some(other);
    }
    let lower: Vec<String> = (text.split_whitespace().filter(|w| !w.contains('/')))
        .map(str::to_lowercase)
        .collect();
    let mut hits: Vec<(usize, &str)> = TONGUES
        .iter()
        .map(|(name, list)| {
            let of = |w: &&str| list.split_whitespace().any(|l| l == *w);
            (lower.iter().flat_map(|w| words(w)).filter(of).count(), *name)
        })
        .collect();
    hits.sort_by(|a, b| b.0.cmp(&a.0));
    (hits[0].0 >= 2 && hits[0].0 > hits[1].0).then_some(hits[0].1)
}

/// #517: what [`language`] says of a question against its request. `asked` is the question with its
/// options.
#[derive(Debug, Default, PartialEq)]
enum Spoke {
    /// The same language, or no question.
    #[default]
    Same,
    /// `(the request's language, the question's)`: the reply fails.
    Other(&'static str, &'static str),
    /// One of the two could not be told. It fails nothing, and the summary counts it.
    Untold,
}

fn spoke(request: &str, asked: &str) -> Spoke {
    match (language(request), language(asked)) {
        (Some(want), Some(got)) if want != got => Spoke::Other(want, got),
        (Some(_), Some(_)) => Spoke::Same,
        _ => Spoke::Untold,
    }
}

/// A question as a row records it: `text [a | b]`, or the text alone.
fn row_question(text: &str, options: &[parse::Opt]) -> String {
    let opts: Vec<&str> = options.iter().map(|o| o.label.as_str()).collect();
    if opts.is_empty() {
        text.to_string()
    } else {
        format!("{text} [{}]", opts.join(" | "))
    }
}

/// The output type a reply is, for `out_is`; `None` for a question.
fn reply_type(r: &Reply) -> Option<&'static str> {
    Some(match r {
        Reply::Question { .. } | Reply::Batch(_) => return None,
        Reply::Prompt(_) => "prompt",
        Reply::Text(_) => "text",
        Reply::Format { .. } => "format",
        Reply::Steps { command: false, .. } => "steps",
        Reply::Steps { command: true, .. } => "command",
        Reply::Hint(_) => "hint",
        Reply::Untagged(_) => "untagged",
        Reply::Answer { .. } => "answer",
        Reply::Unsupported(k) => k,
    })
}

fn out_name(t: OutType) -> &'static str {
    match t {
        OutType::Auto => "auto",
        OutType::Prompt => "prompt",
        OutType::Steps => "steps",
        OutType::Command => "command",
        OutType::Text => "text",
        OutType::Format => "format",
        OutType::Hint => "hint",
    }
}

#[derive(Debug, Default, PartialEq)]
struct Grade {
    asked: bool,
    question: String,
    /// For `ask`: the question named one of `ask_any` (true when there is none).
    on_target: bool,
    /// For `write`: the `must` facts the reply lacks.
    missing: Vec<String>,
    /// A reply of another type than the case's `out_is`: the type it was.
    wrong_type: Option<&'static str>,
    /// The question's language against the request's (#517).
    spoke: Spoke,
    /// The `must_not` words the reply has.
    forbidden: Vec<String>,
    /// A reply the panel refuses or that was cut off: it fails every case.
    refused: bool,
    /// For an Explain answer (#1405): the `lead` terms its first paragraph lacks.
    lead_missing: Vec<String>,
    /// For an Explain answer: whether it ends with a `<prompt>` for the agent.
    ready: Option<bool>,
    /// For an Explain answer: `ready` is not what the case's `agent_prompt` says.
    ready_wrong: bool,
    /// For an Explain answer (#1570): whether its flow draws, one of [`MERMAID`].
    mermaid: Option<&'static str>,
    /// For an Explain answer whose flows all draw (#2298): whether one marks the
    /// user's step and whether one says what the user must do ([`flow_marks`]).
    flow_marks: Option<Marks>,
    /// For an Explain answer whose case lists what changed (#1613): whether it
    /// cites only listed items, one of [`GROUNDING`].
    grounding: Option<&'static str>,
    /// For an Explain answer (#935 W8): the template's sections it holds, in reply
    /// order ([`sections::found`]).
    sections: Option<Vec<&'static str>>,
    /// For an Explain answer with an Options block: whether it has the template's
    /// shape ([`sections::options_shape`]).
    options_shape: Option<bool>,
    pass: bool,
}

/// What an Explain answer's flow did (#1570), as its row and the summary say it.
const MERMAID: [&str; 4] = ["none", "drawn", "dropped", "not_drawn"];

/// Whether an Explain answer's flow draws, one of [`MERMAID`]: `none` with no
/// flow ([`highlight::flow_body`], the one rule for which fence draws as one),
/// `not_drawn` when any of them fails [`flow::parse`], `dropped` when one's
/// ledger names what its drawing leaves out, else `drawn`.
fn mermaid_draws(answer: &str) -> &'static str {
    let flows = flows(answer);
    if flows.is_empty() {
        "none"
    } else if flows.iter().any(Result::is_err) {
        "not_drawn"
    } else if flows.iter().flatten().any(|f| !f.dropped.is_empty()) {
        "dropped"
    } else {
        "drawn"
    }
}

/// Each flow in an Explain answer, parsed: every fence that draws as one
/// ([`highlight::flow_body`], the one rule for which fence is a flow), through
/// [`flow::parse`], in reply order. [`mermaid_draws`] and [`flow_marks`] read it.
fn flows(answer: &str) -> Vec<Result<flow::Flow, String>> {
    let lines: Vec<&str> = answer.lines().collect();
    highlight::split(&lines)
        .iter()
        .filter_map(|p| highlight::flow_body(p, &lines))
        .map(|body| flow::parse(&body))
        .collect()
}

/// What an Explain answer's flows mark (#2298), read through [`flow::Flow`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Marks {
    /// A flow has a step the drawing marks as the user's: [`flow::Flow::current`].
    here: bool,
    /// A flow holds a NEED FROM YOU note: [`flow::Flow::need`].
    need: bool,
}

/// What an Explain answer's flows mark (#2298): `None` with no flow, and with any
/// flow that fails [`flow::parse`], so an answer is scored only when all its flows
/// draw; else whether any of them marks the user's step and whether any says
/// what the user must do.
fn flow_marks(answer: &str) -> Option<Marks> {
    let flows: Vec<flow::Flow> = flows(answer).into_iter().collect::<Result<_, _>>().ok()?;
    if flows.is_empty() {
        return None;
    }
    Some(Marks {
        here: flows.iter().any(|f| f.current().is_some()),
        need: flows.iter().any(|f| !f.need.is_empty()),
    })
}

/// Whether an Explain answer cites only what its case's list holds (#1613), as its
/// row and the summary say it.
const GROUNDING: [&str; 3] = ["none", "grounded", "ungrounded"];

/// Whether `text`, an Explain answer and its `<prompt>`, cites only items of `list`,
/// one of [`GROUNDING`]: `none` when it cites nothing ([`cites`]). A sha of 7 to 11
/// digits is a listed commit's when that commit's sha starts with it, a longer one
/// when it starts with that sha; a `#N` is a listed PR's or issue's alike.
fn grounding(text: &str, list: &[Item]) -> &'static str {
    let listed = |t: &str| {
        list.iter().any(|i| match i.kind {
            Kind::Commit | Kind::Rewritten => i.cite.starts_with(t) || t.starts_with(i.cite.as_str()),
            Kind::Pr | Kind::Issue => i.cite == t,
            Kind::Ci => false,
        })
    };
    let got = cites(text);
    if got.is_empty() {
        "none"
    } else if got.iter().all(|t| listed(t)) {
        "grounded"
    } else {
        "ungrounded"
    }
}

/// The words of `text`: its runs of letters and digits.
fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty())
}

/// The shas and `#N`s `text` cites (#1613). A sha is a word of 7 to 40 lowercase hex
/// digits with a digit and a letter in it, so a number or a word such as "defaced"
/// is none. A `#N` is `#` and digits with no letter or digit right after.
fn cites(text: &str) -> Vec<&str> {
    let hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
    let sha = |w: &&str| {
        (7..=40).contains(&w.len())
            && w.bytes().all(hex)
            && w.bytes().any(|b| b.is_ascii_digit())
            && w.bytes().any(|b| b.is_ascii_lowercase())
    };
    let mut out: Vec<&str> = words(text).filter(sha).collect();
    for (at, _) in text.match_indices('#') {
        let end = at + 1 + text[at + 1..].bytes().take_while(u8::is_ascii_digit).count();
        if end > at + 1 && !text[end..].starts_with(char::is_alphanumeric) {
            out.push(&text[at..end]);
        }
    }
    out
}

fn grade(c: &Case, raw: &str) -> Grade {
    let p = parsed(c, raw);
    let reply = p.reply.clone();
    let mut g = Grade::default();
    let Some(text) = shown(p) else {
        g.refused = true;
        return g;
    };
    // a batch is asked as a whole: an ask_any term may be in any one of its questions
    let asked: Vec<String> = match &reply {
        Reply::Question { text, options } => vec![row_question(text, options)],
        Reply::Batch(qs) => qs.iter().map(|q| row_question(&q.text, &q.options)).collect(),
        _ => vec![],
    };
    if !asked.is_empty() {
        g.asked = true;
        g.question = match &asked[..] {
            [one] => one.clone(),
            many => many
                .iter()
                .enumerate()
                .map(|(i, q)| format!("{}. {q}", i + 1))
                .collect::<Vec<_>>()
                .join(" "),
        };
        g.on_target = c.ask_any.is_empty() || c.ask_any.iter().any(|w| asked.iter().any(|q| ask_term(q, w)));
        g.spoke = spoke(&c.request, &asked.join(" "));
    }
    if !g.asked {
        g.missing = c.must.iter().filter(|m| !has(&text, m)).cloned().collect();
    }
    if let Reply::Answer { text: answer, ready } = &reply {
        let first = first_paragraph(answer);
        g.lead_missing = c.lead.iter().filter(|m| !has(first, m)).cloned().collect();
        g.ready = Some(ready.is_some());
        g.ready_wrong = c.agent_prompt.is_some_and(|want| want != ready.is_some());
        g.mermaid = Some(mermaid_draws(answer));
        g.flow_marks = flow_marks(answer);
        g.sections = Some(sections::found(answer, ready.is_some()));
        g.options_shape = sections::options_shape(answer);
        // the answer as shown, its `<prompt>` included, against the case's list only
        g.grounding = c.changes.as_ref().map(|l| grounding(&text, &l.items));
    }
    g.wrong_type = c.out_is.and_then(|want| reply_type(&reply).filter(|t| *t != out_name(want)));
    g.forbidden = c.must_not.iter().filter(|m| has_unnegated(&text, m)).cloned().collect();
    let asked_well = g.asked && g.on_target && !matches!(g.spoke, Spoke::Other(..));
    let answered = g.lead_missing.is_empty() && !g.ready_wrong;
    let wrote_well = !g.asked && g.missing.is_empty() && g.wrong_type.is_none() && answered;
    g.pass = g.forbidden.is_empty()
        && match c.expect {
            Expect::Ask => asked_well,
            Expect::Write => wrote_well,
            Expect::Either => asked_well || wrote_well,
        };
    g
}

#[derive(Debug)]
struct Opts {
    cases: PathBuf,
    /// The held-out file loaded beside `cases` (#783); `--cases` drops it.
    blind: Option<PathBuf>,
    model: String,
    runs: usize,
    jobs: usize,
    only: Option<String>,
    out: Option<PathBuf>,
    check: bool,
    /// Two `--out` files: compared offline, no calls.
    compare: Option<(PathBuf, PathBuf)>,
    /// `--compare` pairs a case whose rows on one side carry two prompt hashes.
    allow_mixed: bool,
    /// The cost ledger; default `cost.tsv` next to `--out`.
    ledger: Option<PathBuf>,
    /// `explore:` cases run as the text call, on the same folder.
    no_explore: bool,
    /// No user settings or CLAUDE.md, and a fresh cwd per call (#598).
    hermetic: bool,
    /// Also grade each reply with the LLM judge (#419), beside the keyword checks.
    judge: bool,
    /// Print a held-out case's failing reply or error, under a warning, for the
    /// owner or a listed reader rerunning one case (#792). Never into `--out`.
    show_holdout: bool,
    /// `--router-prompt`: the file and its text, sent as every call's system
    /// prompt in place of the write prompt (#789).
    router: Option<(PathBuf, String)>,
    /// The work folder's source every call sends: session, or pane-cwd with
    /// `--pane-cwd-source` (#1387).
    work_source: Source,
    /// `--judge-model`: the model every judge call uses when given; without it each
    /// judge runs on its own default ([`Opts::model_for`]).
    judge_model: Option<String>,
    /// A labelled file: run the judge on it and print its agreement with the owner.
    calibrate: Option<PathBuf>,
    /// A purpose-question fixture: calibrate the `@purpose` judge on it (#702 H2).
    purpose_calibrate: Option<PathBuf>,
    split: judge::Split,
    /// Ask the judge whether each changed prompt line paraphrases a held-out
    /// case (#710).
    overlap: bool,
    /// `--overlap`'s lines: those `git diff BASE -- tui/prompts` adds.
    base: String,
    /// `--overlap`'s lines: those of the second file the first lacks.
    from_to: Option<(PathBuf, PathBuf)>,
}

impl Opts {
    /// The model a judge runs on: `--judge-model` when given, else that judge's
    /// own `default`. Each judge call takes its model from [`Opts::reply_model`]
    /// or [`Opts::overlap_model`].
    fn model_for(&self, default: &'static str) -> &str {
        self.judge_model.as_deref().unwrap_or(default)
    }

    /// The model of every judge but the overlap check: the reply judges of
    /// `--judge` and `--calibrate`, and the `@purpose` judge. [`judge::DEFAULT_MODEL`]
    /// by default.
    fn reply_model(&self) -> &str {
        self.model_for(judge::DEFAULT_MODEL)
    }

    /// The `--overlap` check's model, [`overlap::DEFAULT_MODEL`] by default.
    fn overlap_model(&self) -> &str {
        self.model_for(overlap::DEFAULT_MODEL)
    }
}

/// `--router-prompt`'s file and its text, read once at start-up. A file that
/// cannot be read, is not UTF-8 or holds only blanks is an error naming the flag.
fn router_prompt(p: PathBuf) -> Result<(PathBuf, String), String> {
    let err = |why: String| format!("--router-prompt {}: {why}", p.display());
    let text = std::fs::read_to_string(&p).map_err(|e| err(e.to_string()))?;
    if text.trim().is_empty() {
        return Err(err("empty".into()));
    }
    Ok((p, text))
}

/// The held-out file (#783), from the crate's root.
const BLIND: &str = "evals/panel/holdout-blind.txt";

fn opts(args: impl IntoIterator<Item = String>) -> Result<Opts, String> {
    let mut o = Opts {
        cases: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("evals/panel/cases.txt"),
        blind: Some(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(BLIND)),
        model: "auto".into(),
        // One run is not enough to judge a change: a case can pass 3/3, then 2/3.
        runs: 3,
        jobs: 4,
        only: None,
        out: None,
        check: false,
        purpose_calibrate: None,
        compare: None,
        allow_mixed: false,
        ledger: None,
        no_explore: false,
        hermetic: true,
        judge: false,
        show_holdout: false,
        router: None,
        work_source: Source::Session,
        judge_model: None,
        calibrate: None,
        split: judge::Split::All,
        overlap: false,
        base: "HEAD".into(),
        from_to: None,
    };
    let (mut from, mut to, mut base) = (None, None, None);
    let mut runs_given = false;
    let mut a = args.into_iter();
    while let Some(k) = a.next() {
        let mut val = || a.next().ok_or(format!("{k} needs a value"));
        match k.as_str() {
            "--cases" => (o.cases, o.blind) = (val()?.into(), None),
            "--model" => o.model = val()?,
            "--runs" => {
                o.runs = val()?.parse().map_err(|e| format!("--runs: {e}"))?;
                runs_given = true
            }
            "--jobs" => o.jobs = val()?.parse().map_err(|e| format!("--jobs: {e}"))?,
            "--only" => o.only = Some(val()?),
            "--out" => o.out = Some(val()?.into()),
            "--check" => o.check = true,
            "--no-explore" => o.no_explore = true,
            "--no-hermetic" => o.hermetic = false,
            "--allow-mixed" => o.allow_mixed = true,
            "--ledger" => o.ledger = Some(val()?.into()),
            "--judge" => o.judge = true,
            "--show-holdout" => o.show_holdout = true,
            "--router-prompt" => o.router = Some(router_prompt(val()?.into())?),
            "--pane-cwd-source" => o.work_source = Source::PaneCwd,
            "--judge-model" => o.judge_model = Some(val()?),
            "--calibrate" => o.calibrate = Some(val()?.into()),
            "--purpose-calibrate" => o.purpose_calibrate = Some(val()?.into()),
            "--split" => o.split = judge::Split::parse(&val()?)?,
            "--overlap" => o.overlap = true,
            "--base" => base = Some(val()?),
            "--from" => from = Some(PathBuf::from(val()?)),
            "--to" => to = Some(PathBuf::from(val()?)),
            "--compare" => {
                let two = (a.next(), a.next());
                let (Some(x), Some(y)) = two else {
                    return Err("--compare needs two files".into());
                };
                o.compare = Some((x.into(), y.into()))
            }
            _ => return Err(format!("unknown argument {k}")),
        }
    }
    o.jobs = o.jobs.max(1);
    // the flag is for rerunning one case: a sweep with it prints every held-out failure
    if o.show_holdout && o.only.is_none() {
        return Err("--show-holdout needs --only: it reruns a held-out case, never a sweep".into());
    }
    // one paid call on one case, as the stop rule in docs/contributing/panel-evals.md says
    if o.show_holdout && o.judge {
        return Err("--show-holdout makes one call: --judge adds another".into());
    }
    if o.show_holdout && !(runs_given && o.runs == 1) {
        return Err("--show-holdout makes one call: add --runs 1".into());
    }
    o.runs = o.runs.max(1);
    if !o.overlap && (from.is_some() || to.is_some() || base.is_some()) {
        return Err("--from, --to and --base are for --overlap".into());
    }
    o.from_to = match (from, to) {
        (Some(f), Some(t)) => Some((f, t)),
        (None, None) => None,
        _ => return Err("--from and --to go together".into()),
    };
    if let Some(b) = base {
        if o.from_to.is_some() {
            return Err("--base is for git diff, not --from and --to".into());
        }
        if b.starts_with('-') {
            return Err(format!("--base: {b} is not a revision"));
        }
        o.base = b;
    }
    // a mode that sends no panel prompt would run with a flag that changes the prompt silently ignored
    let offline = [
        ("--compare", o.compare.is_some()),
        ("--calibrate", o.calibrate.is_some()),
        ("--purpose-calibrate", o.purpose_calibrate.is_some()),
        ("--overlap", o.overlap),
    ];
    let changes = [
        ("--router-prompt replaces the panel's prompt", o.router.is_some()),
        ("--pane-cwd-source changes the panel's prompt", o.work_source != Source::Session),
    ];
    if let Some((flag, _)) = changes.iter().find(|(_, on)| *on)
        && let Some((mode, _)) = offline.iter().find(|(_, on)| *on)
    {
        return Err(format!("{flag}: {mode} sends none"));
    }
    Ok(o)
}

/// Set in a call's environment to the real claude: the rig, run as that call,
/// execs it with `--output-format json --verbose` first, so the panel's own
/// Request runs the call unchanged and a text call's reply carries its cost. A
/// reading call asks for `stream-json` itself, and the panel's reader gives its
/// cost and its reads ([`Request::events`]).
const AS_CLAUDE: &str = "PANEL_EVAL_AS_CLAUDE";

/// Set beside [`AS_CLAUDE`] to `1`: the wrapped call is hermetic.
const HERMETIC: &str = "PANEL_EVAL_HERMETIC";

/// What a hermetic call adds: no setting source at all. `user` alone is not
/// enough: under `$HOME`, `project` finds `~/.claude/CLAUDE.md` as an ancestor's
/// `.claude/CLAUDE.md` (probed with claude 2.1.319, #598).
const HERMETIC_FLAGS: [&str; 2] = ["--setting-sources", ""];

/// What the rig runs as the call's claude: the real one, json first unless the
/// call names its own format, then the call's own argv, with the variables gone so
/// claude's children never see them. A hermetic call loads no setting source.
fn claude_command(real: &OsStr, args: impl IntoIterator<Item = OsString>, hermetic: bool) -> std::process::Command {
    let args: Vec<OsString> = args.into_iter().collect();
    let mut c = std::process::Command::new(real);
    // a reading call (read_only) asks for stream-json itself: never a second format
    if !args.iter().any(|a| a == "--output-format") {
        c.args(["--output-format", "json", "--verbose"]);
    }
    if hermetic && !args.iter().any(|a| a == HERMETIC_FLAGS[0]) {
        c.args(HERMETIC_FLAGS);
    }
    c.args(args).env_remove(AS_CLAUDE).env_remove(HERMETIC);
    c
}

/// What a finished call gives its row ([`finished`]).
#[derive(Debug, Default, PartialEq)]
struct Finished {
    reply: String,
    usage: Spent,
    /// Why the call failed; `None` when it answered.
    err: Option<String>,
    /// The files a reading call read; `None` for a text call.
    read: Option<Vec<String>>,
    /// What a reading call read and searched, one line a tool call.
    calls: Option<Vec<String>>,
}

/// What a finished call gives its row. A reading call's (`reads`) all comes from the
/// panel's own reader: its answer, its error in the panel's words, its reads from
/// `events` ([`Request::events`]), a failed call's too, and what it spent. A text
/// call's answer is claude's json, which [`claude_command`] asks for, read by
/// [`unwrap_json`]; it has no tools, so no reads. A failed call's usage is empty
/// either way.
fn finished(answer: Result<String, Fail>, events: Option<&Events>, reads: bool) -> Finished {
    if reads {
        let (read, calls) = (events.map(Events::files_read), events.map(Events::tool_calls));
        return match answer {
            Ok(reply) => Finished {
                reply,
                usage: events.map(Events::spent).unwrap_or_default(),
                err: None,
                read,
                calls,
            },
            Err(f) => Finished {
                err: Some(f.to_string()),
                read,
                calls,
                ..Finished::default()
            },
        };
    }
    match answer {
        Ok(out) => match unwrap_json(&out) {
            Ok((reply, usage)) => Finished {
                reply,
                usage,
                ..Finished::default()
            },
            Err(e) => Finished {
                err: Some(e.to_string()),
                ..Finished::default()
            },
        },
        // A non-zero exit puts the json's one line in the error; its message is why.
        Err(f) => {
            let f = f.to_string();
            Finished {
                err: Some(unwrap_json(&f).err().map_or(f, |e| e.to_string())),
                ..Finished::default()
            }
        }
    }
}

/// The real claude to exec as, when the rig is run as a call's claude. Only for
/// the argv Request sends, which starts with `-p`: a variable leaked into the
/// owner's shell must not turn `--check`, `--compare` or a plain run into a call.
fn as_claude(var: Option<OsString>, first: Option<&OsStr>) -> Option<OsString> {
    var.filter(|_| first == Some(OsStr::new("-p")))
}

/// Whether the wrapped call is hermetic, from [`HERMETIC`]: only `1` is.
fn hermetic_wanted(var: Option<OsString>) -> bool {
    var.is_some_and(|v| v == "1")
}

/// Sets what the wrapped call reads, [`AS_CLAUDE`] and [`HERMETIC`], and
/// returns whether a call will now run hermetic, read back from the
/// environment: what the calls get, which the fingerprint reports.
///
/// # Safety
/// No other thread may read or write the environment meanwhile.
unsafe fn hand_off(real: &str, hermetic: bool) -> bool {
    let held = test_env::env_lock();
    // SAFETY: the caller's
    unsafe {
        test_env::set_var(&held, AS_CLAUDE, real);
        if hermetic {
            test_env::set_var(&held, HERMETIC, "1");
        } else {
            test_env::remove_var(&held, HERMETIC);
        }
    }
    drop(held);
    hermetic_wanted(std::env::var_os(HERMETIC))
}

/// The call the wrapper runs for `args`, hermetic as `var` says.
fn wrapped_command(real: &OsStr, args: impl IntoIterator<Item = OsString>, var: Option<OsString>) -> std::process::Command {
    claude_command(real, args, hermetic_wanted(var))
}

/// The call the wrapper runs for `args`, hermetic as [`HERMETIC`] in this
/// process's environment says: what [`exec_claude`] execs.
fn from_env(real: &OsStr, args: impl IntoIterator<Item = OsString>) -> std::process::Command {
    wrapped_command(real, args, std::env::var_os(HERMETIC))
}

/// The rig as the call's claude: exec, so the pid, its process group and its
/// death signal stay the ones Request set up.
fn exec_claude(real: &OsStr) -> ! {
    use std::os::unix::process::CommandExt;
    let e = from_env(real, std::env::args_os().skip(1)).exec();
    eprintln!("panel_eval: {}: {e}", real.to_string_lossy());
    std::process::exit(127);
}

struct Job {
    case: usize,
    run: usize,
    explore: bool,
    /// Whether the call reads a folder, an exploring write's or an Explain's (#1647):
    /// only its row records what it read.
    reads: bool,
    model: String,
    /// The system prompt's hash.
    system: u64,
    /// The hash of the prompt files the job's call read (`prompts::files_hash`).
    prompt: String,
    /// The call's user prompt as it was sent: what the due judge reads of an Explain
    /// case (#935 W8).
    sent: String,
    req: Request,
    started: Instant,
}

/// One finished call of a case: what a run prints of it and writes to `--out`.
struct Ended<'a> {
    case: &'a Case,
    run: usize,
    model: &'a str,
    /// The system prompt's hash.
    system: u64,
    prompt: &'a str,
    ms: u128,
    /// Why the call failed; `None` when it answered.
    err: Option<String>,
    /// What kind of failure `err` is ([`fail_class`]): all a held-out case shows of it.
    class: &'static str,
    /// `None` for a failed call.
    grade: Option<Grade>,
    usage: Spent,
    reply: &'a str,
    explore: bool,
    /// The files an exploring call read; `None` for a text call.
    read: Option<Vec<String>>,
    /// What an exploring call read and searched ([`Finished::calls`]).
    calls: Option<Vec<String>>,
    /// Whether the run has `--router-prompt`: its rows carry a `label` (#789).
    router: bool,
}

/// The one place that decides what a run shows of a case (#792). A tune case
/// (`held` false) shows what `full` builds. A held-out case shows what `blind`
/// builds: its id, pass or fail and counts, never its text. That is no must,
/// must_not or ask_any phrase, kind, question, reply, reads, judge critique,
/// or error text, which may echo its input.
fn show_case<T>(held: bool, full: impl FnOnce() -> T, blind: impl FnOnce() -> T) -> T {
    if held { blind() } else { full() }
}

/// The `--out` fields a held-out case's row keeps (#792): none holds its
/// phrases. Every other field, one added later included, is null on that row:
/// the reply holds a passing case's must phrases, and the reads its searches.
const HELD_FIELDS: [&str; 45] = [
    "id",
    "expect",
    "run",
    "model",
    "system",
    "prompt",
    "ms",
    "error",
    "asked",
    "pass",
    "wrong_type",
    "cost_usd",
    "in_tokens",
    "out_tokens",
    "refused",
    "holdout",
    "explore",
    "env",
    "missing_n",
    "forbidden_n",
    "files_read_n",
    "judge",
    "judge_model",
    "judge_cost_usd",
    "rubric",
    // #789: a router reply's label is one of three fixed words, ask, write or
    // other ([`router_label`]), never the reply's text, so it holds no phrase
    "label",
    // #1405: an Explain row's flow is the word explain, and the rest a bool or a count
    "flow",
    "ready",
    "ready_wrong",
    "lead_missing_n",
    // #1570: one of the four words of [`MERMAID`], never the reply's text
    "mermaid",
    // #2298: booleans read from the parsed flows, never their text
    "flow_here",
    "flow_need",
    // #1613: one of the three words of [`GROUNDING`], never a sha or #N it cites
    "grounding",
    // #935 W8: names of [`sections::NAMES`] and booleans, never the reply's text
    "sections_found",
    "sections_in_order",
    "options_shape",
    // #935 W8: the due judge's names and booleans, its model, a cost and a hash;
    // never its answer's text, which may echo the case
    "sections_due",
    "sections_due_model",
    "sections_due_cost_usd",
    "sections_due_hash",
    // #935 W8: the quality judge's names and ok or weak, its model, a cost and a hash
    "sections_quality",
    "sections_quality_model",
    "sections_quality_cost_usd",
    "sections_quality_hash",
];

/// Why a `--show-holdout` run refuses to start, and the fix.
const SHOW_ONE: &str = "--show-holdout needs --only <exact id> matching one case";

/// The line a `--show-holdout` run prints first, before any case (#792).
const SHOW_BANNER: &str = "warning: --show-holdout is on: this run prints held-out case text; \
    a tuning session must not read it";

/// What a failed call was, in words of the rig's own: a timeout, a budget
/// stop, or any other failure.
fn fail_class(answer: &Result<String, Fail>) -> &'static str {
    match answer {
        Err(Fail::Timeout) => "took too long",
        Err(Fail::Budget { .. }) => "stopped at its budget",
        _ => "call failed",
    }
}

/// A held-out case's `row`: `missing_n`, `forbidden_n` and `files_read_n`
/// count its lists, and each field outside [`HELD_FIELDS`] is null.
fn blind_row(mut row: serde_json::Value) -> serde_json::Value {
    let Some(m) = row.as_object_mut() else {
        return row;
    };
    let lists = [
        ("missing", "missing_n"),
        ("forbidden", "forbidden_n"),
        ("files_read", "files_read_n"),
        ("lead_missing", "lead_missing_n"),
    ];
    for (list, n) in lists {
        if let Some(l) = m.get(list).and_then(|l| l.as_array()) {
            let len = l.len();
            m.insert(n.into(), len.into());
        }
    }
    for (k, v) in m.iter_mut() {
        if !HELD_FIELDS.contains(&k.as_str()) {
            *v = serde_json::Value::Null;
        }
    }
    // `label` is held for router_label's three words only: any other value
    // a later writer puts there may be case text
    if let Some(l) = m.get_mut("label")
        && !matches!(l.as_str(), Some("ask" | "write" | "other"))
    {
        *l = serde_json::Value::Null;
    }
    row
}

/// A `--router-prompt` reply's label (#789): `ask` or `write` when the reply,
/// trimmed and lowercased with one trailing `.` allowed, is that word, else
/// `other`. The set is closed: a held-out row keeps the label, never the reply.
fn router_label(reply: &str) -> &'static str {
    let word = reply.trim().to_lowercase();
    match word.strip_suffix('.').unwrap_or(&word) {
        "ask" => "ask",
        "write" => "write",
        _ => "other",
    }
}

/// Whether an `--out` row is a held-out case's; a row that does not say is.
fn held_row(row: &serde_json::Value) -> bool {
    row["holdout"].as_bool() != Some(false)
}

impl Ended<'_> {
    /// The run's line for this call: mark, id, kind, want, ms, then what went
    /// wrong. A held-out case's has no kind, and only counts or the failure's
    /// class for what.
    fn line(&self) -> String {
        let c = self.case;
        let mark = match (&self.err, &self.grade) {
            (Some(_), _) => "ERR ",
            (_, Some(g)) if g.pass => "ok  ",
            _ => "FAIL",
        };
        let full = || (c.kind.as_str(), self.what());
        let (kind, what) = show_case(c.holdout, full, || ("", self.held_detail()));
        let want = c.expect.as_str();
        let what = match &self.read {
            Some(r) => format!("[read {}] {what}", r.len()),
            None => what,
        };
        format!("{mark} {:<24} {:<13} want {want:<6} {:>6} ms  {what}", c.id, kind, self.ms)
    }

    /// What a run prints for this call: its [`line`](Self::line), and with
    /// `--show-holdout` (`show`) a held-out case's failing reply or error.
    fn printed(&self, show: bool) -> String {
        match self.unveiled().filter(|_| show) {
            Some(text) => format!("{}\n{text}", self.line()),
            None => self.line(),
        }
    }

    /// A held-out case's failing reply or full error under a warning line;
    /// `None` for a tune case or a pass.
    fn unveiled(&self) -> Option<String> {
        let id = &self.case.id;
        let text = match (&self.err, &self.grade) {
            _ if !self.case.holdout => return None,
            (Some(e), _) => format!("error: {e}"),
            (None, Some(g)) if !g.pass => format!("reply: {}", self.reply.trim_end()),
            _ => return None,
        };
        let warn = "a tuning session must not read it";
        Some(format!("warning: --show-holdout prints held-out case {id}; {warn}\n{text}"))
    }

    /// What a held-out case's line says went wrong: counts, or the class of a
    /// failed call.
    fn held_detail(&self) -> String {
        let g = match (&self.err, &self.grade) {
            (None, Some(g)) => g,
            _ => return format!("held out: {}", self.class),
        };
        let n = [
            ("has", g.forbidden.len()),
            ("missing", g.missing.len()),
            ("lead missing", g.lead_missing.len()),
            ("prompt wrong", usize::from(g.ready_wrong)),
            ("other language", usize::from(matches!(g.spoke, Spoke::Other(..)))),
        ];
        let n = n.iter().filter(|(_, k)| *k > 0).map(|(w, k)| format!("{w} {k}"));
        let n = n.collect::<Vec<_>>().join(", ");
        match n.is_empty() {
            true => "held out".into(),
            false => format!("held out: {n}"),
        }
    }

    /// What a tune case's line says went wrong, its phrases included.
    fn what(&self) -> String {
        let (c, g) = (self.case, &self.grade);
        let did = if c.flow == CaseFlow::Explain { "answered" } else { "wrote" };
        match (&self.err, g) {
            (Some(e), _) => e.clone(),
            (_, Some(g)) if g.refused => "refused by the panel (a file edit) or cut off".into(),
            (_, Some(g)) if !g.forbidden.is_empty() => format!("has: {}", g.forbidden.join("; ")),
            (
                _,
                Some(Grade {
                    spoke: Spoke::Other(want, got),
                    question,
                    ..
                }),
            ) => {
                format!("asked in {got}, the request is in {want}: {question}")
            }
            (_, Some(g)) if g.asked => format!("asked: {}", g.question),
            (_, Some(g)) if g.wrong_type.is_some() => {
                let want = c.out_is.map_or("", out_name);
                format!("wrote a {}, want {want}", g.wrong_type.unwrap_or(""))
            }
            (_, Some(g)) if !g.missing.is_empty() => format!("{did}, missing: {}", g.missing.join("; ")),
            (_, Some(g)) if !g.lead_missing.is_empty() => format!("{did}, lead missing: {}", g.lead_missing.join("; ")),
            (_, Some(g)) if g.ready_wrong && g.ready == Some(true) => format!("{did} with a <prompt> for the agent, want none"),
            (_, Some(g)) if g.ready_wrong => format!("{did} with no <prompt> for the agent, want one"),
            _ => did.into(),
        }
    }

    /// The `--out` row for this call, with the run's environment `env`. A
    /// held-out case's is [`blind_row`], its error only the failure's class.
    fn row(&self, env: serde_json::Value) -> serde_json::Value {
        let blind = || {
            let mut r = self.full_row(env.clone());
            if self.err.is_some() {
                r["error"] = self.class.into();
            }
            blind_row(r)
        };
        show_case(self.case.holdout, || self.full_row(env.clone()), blind)
    }

    fn full_row(&self, env: serde_json::Value) -> serde_json::Value {
        let (c, g, u) = (self.case, self.grade.as_ref(), &self.usage);
        let mut row = serde_json::json!({
            "id": c.id, "kind": c.kind, "expect": c.expect.as_str(), "run": self.run, "model": self.model,
            "system": format!("{:016x}", self.system), "prompt": self.prompt,
            "ms": self.ms as u64, "error": self.err,
            "asked": g.map(|g| g.asked), "pass": g.map(|g| g.pass),
            "question": g.map(|g| g.question.clone()),
            "missing": g.map(|g| g.missing.clone()),
            "forbidden": g.map(|g| g.forbidden.clone()),
            "wrong_type": g.and_then(|g| g.wrong_type),
            "cost_usd": u.cost_usd,
            "in_tokens": u.in_tokens, "out_tokens": u.out_tokens,
            "refused": g.map(|g| g.refused), "holdout": c.holdout, "reply": self.reply,
            "explore": self.explore, "files_read": self.read, "reads": self.calls, "env": env,
        });
        // a failed call has no reply to label
        if self.router {
            row["label"] = self.err.as_ref().map_or(router_label(self.reply), |_| "other").into();
        }
        // only an Explain row says its flow: a write row stays as it was (#1405)
        if c.flow == CaseFlow::Explain {
            row["flow"] = "explain".into();
            row["ready"] = g.and_then(|g| g.ready).into();
            row["ready_wrong"] = g.map(|g| g.ready_wrong).into();
            row["lead_missing"] = g.map(|g| g.lead_missing.clone()).into();
            row["mermaid"] = g.and_then(|g| g.mermaid).into();
            row["flow_here"] = g.and_then(|g| g.flow_marks).map(|m| m.here).into();
            row["flow_need"] = g.and_then(|g| g.flow_marks).map(|m| m.need).into();
            let found = g.and_then(|g| g.sections.clone());
            row["sections_in_order"] = found.as_deref().map(sections::in_order).into();
            row["sections_found"] = found.into();
            row["options_shape"] = g.and_then(|g| g.options_shape).into();
            // only a case that lists what changed is measured on it: the rest stay as they were (#1613)
            if c.changes.is_some() {
                row["grounding"] = g.and_then(|g| g.grounding).into();
            }
        }
        row
    }
}

fn main() {
    if let Some(real) = as_claude(std::env::var_os(AS_CLAUDE), std::env::args_os().nth(1).as_deref()) {
        exec_claude(&real);
    }
    let o = match opts(std::env::args().skip(1)) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("panel_eval: {e}");
            std::process::exit(2);
        }
    };
    if let Some((a, b)) = &o.compare {
        let read = |p: &PathBuf| {
            let name = p.display().to_string();
            std::fs::read_to_string(p)
                .map_err(|e| format!("{name}: {e}"))
                .and_then(|t| read_rows(&name, &t))
        };
        match read(a).and_then(|ra| Ok((ra, read(b)?))) {
            Ok((ra, rb)) => {
                if let Some(e) = mixed_error(&[(a, &ra), (b, &rb)]).filter(|_| !o.allow_mixed) {
                    eprintln!("panel_eval: {e}");
                    std::process::exit(2);
                }
                print_compare(&[(a, &ra), (b, &rb)])
            }
            Err(e) => {
                eprintln!("panel_eval: {e}");
                std::process::exit(2);
            }
        }
        return;
    }
    if let Some(file) = &o.purpose_calibrate {
        if let Err(e) = purpose_calibrate(file, &o) {
            eprintln!("panel_eval: {e}");
            std::process::exit(2);
        }
        return;
    }
    if let Some(file) = &o.calibrate {
        if let Err(e) = calibrate(file, &o) {
            eprintln!("panel_eval: {e}");
            std::process::exit(2);
        }
        return;
    }
    if o.overlap {
        std::process::exit(overlap_main(&o, Path::new(env!("CARGO_MANIFEST_DIR"))));
    }
    run(&o, std::env::current_exe());
}

/// Why a run with an Explain case cannot start (#1405): `--router-prompt`'s text
/// replaces the write prompt. `None` when it is not given or no case is an Explain.
/// `--judge` takes such a run: its Explain answers go to the due judge (#935 W8).
fn explain_refusal(o: &Opts, cases: &[Case]) -> Option<String> {
    let refused = o.router.is_some() && cases.iter().any(|c| c.flow == CaseFlow::Explain);
    refused.then(|| "--router-prompt is for write cases, and this run has explain cases".to_string())
}

/// A run of the cases `o` names: each call, its line and row, the summary.
/// `me` is the rig's own binary, which wraps each call to read its cost.
fn run(o: &Opts, me: std::io::Result<PathBuf>) {
    let Loaded { cases, from } = run_cases(o).unwrap_or_else(|e| {
        eprintln!("panel_eval: {e}");
        std::process::exit(2);
    });
    // --show-holdout reruns one case: its whole id, never a part of others' or a kind
    let one = matches!(&cases[..], [c] if o.only.as_deref() == Some(c.id.as_str()));
    if o.show_holdout && !one {
        let n = cases.len();
        eprintln!("panel_eval: {SHOW_ONE}; {n} matched");
        std::process::exit(2);
    }
    if let Some(e) = explain_refusal(o, &cases) {
        eprintln!("panel_eval: {e}");
        std::process::exit(2);
    }
    if o.check
        && let Err(e) = check_fixtures(&cases, &Roots::shipped())
    {
        eprintln!("panel_eval: {e}");
        std::process::exit(2);
    }
    println!("{}", check_line(&cases, &from));
    if o.check {
        return;
    }
    // before any call: a run that cannot record its cost does not spend (#1597)
    let ledger = ledger_path(o).unwrap_or_else(|e| {
        eprintln!("panel_eval: {e}");
        std::process::exit(2);
    });
    if o.show_holdout {
        println!("{SHOW_BANNER}");
    }
    let mut call = Call::from_env();
    let version = claude_version(&call.claude);
    let mut wrapped = false;
    // what the calls get, read back: false when the rig cannot wrap them
    let mut hermetic = false;
    match me {
        Ok(me) => {
            wrapped = true;
            // SAFETY: no other thread runs yet: no call has been spawned.
            hermetic = unsafe { hand_off(&call.claude, o.hermetic) };
            call.claude = me.display().to_string();
        }
        Err(e) if o.hermetic => {
            eprintln!("panel_eval: a hermetic run needs the rig's own binary ({e}); --no-hermetic runs without");
            std::process::exit(2);
        }
        Err(e) => eprintln!("panel_eval: no cost recorded, cannot find the rig's own binary: {e}"),
    }
    let mut log = o.out.as_ref().map(|p| {
        std::fs::File::create(p).unwrap_or_else(|e| {
            eprintln!("panel_eval: {}: {e}", p.display());
            std::process::exit(2);
        })
    });
    // A Staged is removed when it drops, so after the last exit: `exit` skips drops.
    let staged = Staged(stage(&cases).unwrap_or_else(|e| {
        eprintln!("panel_eval: {e}");
        std::process::exit(2);
    }));
    let root = std::env::temp_dir().join(format!("panel-eval-cwd-{}", std::process::id()));
    let cwds = match o.hermetic.then(|| std::fs::create_dir(&root)) {
        Some(Err(e)) => {
            eprintln!("panel_eval: {}: {e}", root.display());
            drop(staged);
            std::process::exit(2);
        }
        Some(Ok(())) => Staged(Some(root)),
        None => Staged(None),
    };
    let env = fingerprint(&version, hermetic, cwds.0.as_deref(), call.dir.as_deref(), call.effort, |k| {
        std::env::var_os(k)
    });
    let mut hashes: Vec<u64> = vec![];
    let mut todo: Vec<(usize, usize)> = (0..o.runs).flat_map(|r| (0..cases.len()).map(move |c| (c, r))).collect();
    todo.reverse();
    let mut live: Vec<Job> = vec![];
    // (case, ms, grade); no grade for a call that failed (a timeout, an API error).
    let mut done: Vec<(usize, u128, Option<Grade>)> = vec![];
    let mut costs: Vec<Option<f64>> = vec![];
    let mut reads: Vec<usize> = vec![];
    // with --judge: each row, and what the judge reads of it
    let mut rows: Vec<(serde_json::Value, Judging)> = vec![];
    // each prompt hash the jobs saw, in order. A plain and an exploring write read
    // different files, so each has its own; more than that means an override changed mid-run.
    let mut prompt_sets: Vec<String> = vec![];
    while !todo.is_empty() || !live.is_empty() {
        while live.len() < o.jobs
            && let Some((ci, run)) = todo.pop()
        {
            let c = &cases[ci];
            let path = pane_path(c, staged.0.as_deref());
            let explore = c.explore.is_some() && !o.no_explore;
            // per job, from the call's own read: an override edited mid-run shows in the rows
            let (system, prompt, profile, prompt_files, flow) = panel_call(c, &path, explore, o.work_source);
            let (system, prompt_files) = routed(o.router.as_ref(), system, prompt_files);
            if !prompt_sets.contains(&prompt_files) {
                prompt_sets.push(prompt_files.clone());
            }
            let h = fnv(&system);
            if !hashes.contains(&h) {
                hashes.push(h);
            }
            // --model takes any name, so the route is the rig's, not the App's four;
            // the flow is the App's own (#1405)
            let model = route(&flow, &o.model).model;
            let call = call_in(&call, cwds.0.as_deref(), ci, run).unwrap_or_else(|e| {
                eprintln!("panel_eval: {e}");
                std::process::exit(2);
            });
            // Spawned here, on the main thread: the child's death signal follows it.
            let req = Request::spawn_with(&call, &profile, &system, &prompt, &model);
            live.push(Job {
                case: ci,
                run,
                explore,
                reads: !profile.read_dirs.is_empty(),
                model,
                system: h,
                prompt: prompt_files,
                sent: prompt,
                req,
                started: Instant::now(),
            });
        }
        let mut i = 0;
        while i < live.len() {
            let Some(answer) = live[i].req.poll() else {
                i += 1;
                continue;
            };
            let j = live.swap_remove(i);
            let c = &cases[j.case];
            let ms = j.started.elapsed().as_millis();
            let class = fail_class(&answer);
            // a text call has no tools: its rows say null, not "read none"
            let Finished {
                reply: raw,
                usage,
                err,
                read,
                calls,
            } = finished(answer, j.req.events(), j.reads);
            let g = err.is_none().then(|| grade(c, &raw));
            let end = Ended {
                case: c,
                run: j.run,
                model: &j.model,
                system: j.system,
                prompt: &j.prompt,
                ms,
                err,
                class,
                grade: g,
                usage,
                reply: &raw,
                explore: j.explore,
                read,
                calls,
                router: o.router.is_some(),
            };
            println!("{}", end.printed(o.show_holdout));
            if log.is_some() || o.judge {
                let row = end.row(env.json());
                // with --judge, written once the judge has graded the reply
                match log.as_mut() {
                    Some(f) if !o.judge => {
                        let _ = writeln!(f, "{row}");
                    }
                    _ => rows.push((row, judging(c, &raw, &j.sent, end.calls.clone()))),
                }
            }
            done.push((j.case, ms, end.grade));
            costs.push(usage.cost_usd);
            reads.extend(end.read.map(|r| r.len()));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    summary(&cases, &done, &hashes, o);
    let mut judged_nothing = false;
    let mut judge_usd = None;
    if o.judge {
        let (none, usd) = judge_rows(&mut rows, o, &call.claude, wrapped, log.as_mut());
        (judged_nothing, judge_usd) = (none, Some(usd));
    }
    let label = o
        .out
        .as_ref()
        .and_then(|p| p.file_name())
        .map_or("-".into(), |n| n.to_string_lossy().into_owned());
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let total: f64 = costs.iter().flatten().sum();
    let mut lines = vec![ledger_row(secs, &label, cases.len(), o.runs, total, &prompt_sets.join(","))];
    if let Some(usd) = judge_usd {
        lines.push(ledger_row(
            secs,
            &format!("{label} judge"),
            cases.len(),
            o.runs,
            usd,
            o.reply_model(),
        ));
    }
    for line in lines {
        if let Err(e) = ledger_append(&ledger, &line) {
            eprintln!("panel_eval: ledger {}: {e}", ledger.display());
        }
    }
    println!("environment     {env}");
    if let Some(l) = cost_line(&costs, wrapped) {
        println!("cost            {l}");
    }
    if !reads.is_empty() {
        let n: usize = reads.iter().sum();
        println!(
            "files read      {n} over {} exploring calls, at most {}",
            reads.len(),
            reads.iter().max().unwrap_or(&0)
        );
    }
    if judged_nothing {
        eprintln!("panel_eval: --judge: every judge call failed");
        // exit skips drops: remove the temp dirs first
        drop((staged, cwds));
        std::process::exit(1);
    }
}

/// What the judge reads of case `c`'s reply `raw`: the case's input, its
/// earlier rounds, and what the panel read before it: `None` when unknown, and
/// for a case with refs, whose basket the judge does not see.
fn judge_input(c: &Case, raw: &str, reads: Option<Vec<String>>) -> judge::Input {
    judge::Input {
        window: format!("{} · {} · {}", c.name, c.cmd, c.path),
        out: out_name(c.out).into(),
        screen: c.screen.clone(),
        repo: c.repo.clone(),
        request: c.request.clone(),
        reply: raw.into(),
        // the judge does not see the basket: rule 7 can weigh the reads only
        // when it sees the rest of what the panel saw
        reads: reads.filter(|_| c.refs.is_empty()),
        conversation: c.turns.clone(),
    }
}

/// What `--judge` reads of a row: a write reply for the rubric judge, or an Explain
/// answer for the due judge and the quality judge (#935 W8). An Explain reply that
/// asked goes to neither, and an answer with no section the quality judge reads gets
/// no quality call.
enum Judging {
    Write(judge::Input),
    Explain(Option<due::Input>, Option<quality::Input>),
}

/// What `--judge` reads of case `c`'s reply `raw`, its call's user prompt `sent` and
/// what it read: the rubric judge's input for a write ([`judge_input`]); for an
/// Explain answer the due judge's (the prompt as the panel got it and the answer's
/// lead lines) and the quality judge's (the prompt and each section's own text).
fn judging(c: &Case, raw: &str, sent: &str, reads: Option<Vec<String>>) -> Judging {
    match c.flow {
        CaseFlow::Write => Judging::Write(judge_input(c, raw, reads)),
        CaseFlow::Explain => match parsed(c, raw).reply {
            Reply::Answer { text, ready } => Judging::Explain(
                Some(due::Input {
                    panel: sent.into(),
                    lead: sections::lead(&text),
                }),
                quality::input(sent, sections::bodies(&text, ready.as_deref())),
            ),
            _ => Judging::Explain(None, None),
        },
    }
}

/// `--judge`: grades every answered row, prints each verdict and the summary
/// line, and writes the rows with the judge's fields added. A failed call
/// (`error` set) is not judged: it has no reply. Returns whether every judge
/// call failed.
fn judge_rows(
    rows: &mut [(serde_json::Value, Judging)],
    o: &Opts,
    claude: &str,
    wrapped: bool,
    mut log: Option<&mut std::fs::File>,
) -> (bool, f64) {
    // the rig wraps calls by naming itself as claude: the judge calls the real one
    let real = match wrapped {
        true => std::env::var(AS_CLAUDE).unwrap_or_else(|_| claude.into()),
        false => claude.into(),
    };
    let todo: Vec<usize> = (0..rows.len()).filter(|&i| rows[i].0["error"].is_null()).collect();
    let model = o.reply_model();
    let (writes, inputs): (Vec<usize>, Vec<judge::Input>) = todo
        .iter()
        .filter_map(|&i| match &rows[i].1 {
            Judging::Write(input) => Some((i, input.clone())),
            Judging::Explain(..) => None,
        })
        .unzip();
    let judged = match judge::Scratch::new() {
        Ok(root) => judge::judge_all(&real, model, &inputs, o.jobs, &root.0),
        Err(e) => inputs
            .iter()
            .map(|_| judge::Judged {
                verdict: Err(e.clone()),
                cost_usd: None,
            })
            .collect(),
    };
    println!();
    let errors = judge_apply(rows, &writes, &judged, model);
    let pairs: Vec<(Option<bool>, Option<bool>)> = rows.iter().map(|(r, _)| (r["pass"].as_bool(), r["judge"].as_bool())).collect();
    if let Some(l) = judge_line(&pairs) {
        println!("judge           {l}  ({model})");
    }
    if errors > 0 {
        println!("judge errors    {errors} of {} calls gave no verdict", judged.len());
    }
    let cost: Vec<Option<f64>> = judged.iter().map(|j| j.cost_usd).collect();
    if let Some(l) = cost_line(&cost, true) {
        println!("judge cost      {l}");
    }
    let (explains, due_in): (Vec<usize>, Vec<due::Input>) = todo
        .iter()
        .filter_map(|&i| match &rows[i].1 {
            Judging::Explain(Some(input), _) => Some((i, input.clone())),
            _ => None,
        })
        .unzip();
    let (due_hash, asked) = match due_in.is_empty() {
        true => (None, vec![]),
        false => due::ask_all(&real, model, &due_in, o.jobs),
    };
    let due_cost = due_apply(rows, &explains, &asked, due_hash, model);
    let (quals, rate_in): (Vec<usize>, Vec<quality::Input>) = todo
        .iter()
        .filter_map(|&i| match &rows[i].1 {
            Judging::Explain(_, Some(input)) => Some((i, input.clone())),
            _ => None,
        })
        .unzip();
    let (quality_hash, rated) = match rate_in.is_empty() {
        true => (None, vec![]),
        false => quality::ask_all(&real, model, &rate_in, o.jobs),
    };
    let quality_cost = quality_apply(rows, &quals, &rated, quality_hash, model);
    if let Some(f) = log.as_mut() {
        for (row, _) in rows.iter() {
            let _ = writeln!(f, "{row}");
        }
    }
    // the run judged nothing only when every call of every judge gave no verdict
    let failed = judged
        .iter()
        .map(|j| j.verdict.is_err())
        .chain(asked.iter().map(|a| a.0.is_err()))
        .chain(rated.iter().map(|a| a.0.is_err()));
    (
        judge::every_failed(failed),
        cost.iter().flatten().sum::<f64>() + due_cost + quality_cost,
    )
}

/// Puts a section judge's `asked[n]` on Explain row `idx[n]` (#935 W8): `field`, its
/// verdicts as {name: value(verdict)} or null for a call that gave none, then
/// `<field>_model`, `<field>_cost_usd` and `<field>_hash`, the question's
/// ([`due::ask_with`]). A held-out row keeps what [`HELD_FIELDS`] names.
fn put_verdicts(
    rows: &mut [(serde_json::Value, Judging)],
    idx: &[usize],
    asked: &[due::Asked],
    hash: Option<String>,
    model: &str,
    field: &str,
    value: impl Fn(bool) -> serde_json::Value,
) {
    for (&i, (verdicts, usd)) in idx.iter().zip(asked) {
        let (row, _) = &mut rows[i];
        row[field] = match verdicts {
            Ok(v) => v.iter().map(|&(n, yes)| (n.to_string(), value(yes))).collect(),
            Err(_) => serde_json::Value::Null,
        };
        row[format!("{field}_model")] = model.into();
        row[format!("{field}_cost_usd")] = (*usd).into();
        row[format!("{field}_hash")] = hash.clone().into();
        let r = row.take();
        *row = show_case(held_row(&r), || r.clone(), || blind_row(r.clone()));
    }
}

/// A section judge's last lines (#935 W8): [`error_lines`] under `label`, then its
/// cost line; returns the dollars spent.
fn verdict_tail(label: &str, asked: &[due::Asked]) -> f64 {
    for l in error_lines(label, asked) {
        println!("{l}");
    }
    let cost: Vec<Option<f64>> = asked.iter().map(|a| a.1).collect();
    let head = format!("{label} cost");
    if let Some(l) = cost_line(&cost, true) {
        println!("{head:<16}{l}");
    }
    cost.iter().flatten().sum()
}

/// Puts the due judge's `asked[n]` on Explain row `explains[n]` (#935 W8):
/// `sections_due` ({name: bool}) with its model, cost and `hash` ([`put_verdicts`]).
/// Then prints the due lines and [`verdict_tail`]'s; returns the dollars spent.
fn due_apply(
    rows: &mut [(serde_json::Value, Judging)],
    explains: &[usize],
    asked: &[due::Asked],
    hash: Option<String>,
    model: &str,
) -> f64 {
    if explains.is_empty() {
        return 0.0;
    }
    put_verdicts(rows, explains, asked, hash, model, "sections_due", serde_json::Value::Bool);
    let judged: Vec<&serde_json::Value> = explains.iter().map(|&i| &rows[i].0).collect();
    for l in due_lines(&judged) {
        println!("{l}");
    }
    verdict_tail("sections", asked)
}

/// Puts the quality judge's `rated[n]` on Explain row `idx[n]` (#935 W8):
/// `sections_quality` ({name: "ok" or "weak"}) with its model, cost and `hash`
/// ([`put_verdicts`]). Then prints the quality lines and [`verdict_tail`]'s; returns
/// the dollars spent.
fn quality_apply(rows: &mut [(serde_json::Value, Judging)], idx: &[usize], rated: &[due::Asked], hash: Option<String>, model: &str) -> f64 {
    if idx.is_empty() {
        return 0.0;
    }
    let value = |ok: bool| serde_json::Value::from(if ok { "ok" } else { "weak" });
    put_verdicts(rows, idx, rated, hash, model, "sections_quality", value);
    let judged: Vec<&serde_json::Value> = idx.iter().map(|&i| &rows[i].0).collect();
    for l in quality_lines(&judged) {
        println!("{l}");
    }
    verdict_tail("quality", rated)
}

/// The quality judge's lines (#935 W8) over the rows it gave verdicts for: per
/// section of [`quality::JUDGED`], the share of the answers holding it whose section
/// was ok, then the share of answers whose every judged section was ok.
fn quality_lines(rows: &[&serde_json::Value]) -> Vec<String> {
    let rated: Vec<&serde_json::Map<String, serde_json::Value>> = rows.iter().filter_map(|r| r["sections_quality"].as_object()).collect();
    if rated.is_empty() {
        return vec![];
    }
    let ok = |v: &serde_json::Value| v.as_str() == Some("ok");
    let mut out: Vec<String> = quality::JUDGED
        .iter()
        .map(|&n| {
            let held: Vec<&serde_json::Value> = rated.iter().filter_map(|m| m.get(n)).collect();
            let good = held.iter().filter(|&&v| ok(v)).count();
            format!("quality {n:<8}ok {}", pct(Of(good, held.len())))
        })
        .collect();
    let all = rated.iter().filter(|m| m.values().all(ok)).count();
    out.push(format!("quality all ok  {}", pct_ci(Of(all, rated.len()))));
    out
}

/// The lines that say why section-judge calls gave no verdict (#935 W8), each label
/// padded to the summary's 16 columns: `<label> errors N of M calls gave no verdict`,
/// then each distinct reason once, sorted, with how many calls it stopped. None when
/// every call gave one. No reason quotes an answer or a case ([`due::verdicts`],
/// [`judge::ask_quiet`]).
fn error_lines(label: &str, asked: &[due::Asked]) -> Vec<String> {
    let errors: Vec<&str> = asked.iter().filter_map(|a| a.0.as_ref().err().map(String::as_str)).collect();
    if errors.is_empty() {
        return vec![];
    }
    let (count, each) = (format!("{label} errors"), format!("{label} error"));
    let mut out = vec![format!("{count:<16}{} of {} calls gave no verdict", errors.len(), asked.len())];
    let mut distinct = errors.clone();
    distinct.sort_unstable();
    distinct.dedup();
    for e in distinct {
        let n = errors.iter().filter(|x| **x == e).count();
        out.push(format!("{each:<16}{e} ({n} of {} calls)", asked.len()));
    }
    out
}

/// The due judge's lines (#935 W8) over the rows it gave a verdict for. Per section
/// of [`sections::NAMES`]: how many answers it was due on, the share that held it
/// then and the share that held it when it was not; the lead is due on every
/// answer. Then the share of answers whose sections all match what was due, in the
/// template's order.
fn due_lines(rows: &[&serde_json::Value]) -> Vec<String> {
    let judged: Vec<(Vec<&str>, bool, &serde_json::Value)> = rows
        .iter()
        .filter_map(|r| {
            let found: Vec<&str> = r["sections_found"].as_array()?.iter().filter_map(|v| v.as_str()).collect();
            let due = &r["sections_due"];
            due.is_object().then_some((found, r["sections_in_order"].as_bool()?, due))
        })
        .collect();
    if judged.is_empty() {
        return vec![];
    }
    let is_due = |m: &serde_json::Value, n: &str| n == "lead" || m[n] == serde_json::Value::Bool(true);
    let mut out: Vec<String> = sections::NAMES
        .iter()
        .map(|&n| {
            let (when, not): (Vec<_>, Vec<_>) = judged.iter().partition(|(_, _, m)| is_due(m, n));
            let held_when = when.iter().filter(|(f, _, _)| f.contains(&n)).count();
            let held_not = not.iter().filter(|(f, _, _)| f.contains(&n)).count();
            format!(
                "section {n:<8}due {}/{}  present when due {}  present when not {}",
                when.len(),
                judged.len(),
                pct(Of(held_when, when.len())),
                pct(Of(held_not, not.len()))
            )
        })
        .collect();
    let right = judged
        .iter()
        .filter(|(f, in_order, m)| *in_order && sections::NAMES.iter().all(|n| f.contains(n) == is_due(m, n)))
        .count();
    out.push(format!("sections right  {}", pct_ci(Of(right, judged.len()))));
    out
}

/// Puts `judged[n]` on row `todo[n]` and prints its line; returns the calls
/// that gave no verdict. Those rows keep `judge` null, and `pass` stays the
/// keyword checks' on every row. It reads only each row, never what the judge was
/// sent beside it.
fn judge_apply<T>(rows: &mut [(serde_json::Value, T)], todo: &[usize], judged: &[judge::Judged], model: &str) -> usize {
    let mut errors = 0;
    for (&i, j) in todo.iter().zip(judged) {
        let (row, _) = &mut rows[i];
        errors += usize::from(j.outcome().0.is_none());
        println!("{}", verdict_line(row, j));
        judge::annotate(row, j, model);
        // a held-out row loses the critique annotate wrote, or the judge's error
        let r = row.take();
        *row = show_case(held_row(&r), || r.clone(), || blind_row(r.clone()));
    }
    errors
}

/// The line `--judge` prints for row `row` judged `j`: mark, id, critique. A
/// held-out case's has no critique, and a failed call only its class: the
/// judge's stderr may echo the case it was sent.
fn verdict_line(row: &serde_json::Value, j: &judge::Judged) -> String {
    let (pass, critique) = j.outcome();
    let mark = match pass {
        Some(true) => "ok  ",
        Some(false) => "FAIL",
        None => "ERR ",
    };
    let id = row["id"].as_str().unwrap_or("");
    let blind = || match pass {
        Some(_) => format!("judge {mark} {id}"),
        None => format!("judge {mark} {id}  held out: call failed"),
    };
    show_case(held_row(row), || format!("judge {mark} {id:<24} {critique}"), blind)
}

/// The judge's summary over `(keyword pass, judge pass)` per row: its pass
/// rate with a Wilson interval, and how often it agrees with the keyword
/// checks; rows either side left ungraded count in neither.
fn judge_line(pairs: &[(Option<bool>, Option<bool>)]) -> Option<String> {
    let judged: Vec<bool> = pairs.iter().filter_map(|(_, j)| *j).collect();
    if judged.is_empty() {
        return None;
    }
    let pass = Of(judged.iter().filter(|p| **p).count(), judged.len());
    let both: Vec<(bool, bool)> = pairs.iter().filter_map(|(k, j)| Some(((*k)?, (*j)?))).collect();
    let agree = Of(both.iter().filter(|(k, j)| k == j).count(), both.len());
    Some(format!("pass {}, agrees with the keyword checks {}", pct_ci(pass), pct(agree)))
}

/// A temp dir of the rig's own, removed on drop: the fixture copy, or a
/// hermetic run's root of call folders.
struct Staged(Option<PathBuf>);

impl Drop for Staged {
    fn drop(&mut self) {
        if let Some(d) = &self.0 {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}

/// The call for run `run` of case `ci`: under a hermetic run's `root`, a fresh
/// folder of its own as the cwd, which then holds only the prompt file; else
/// `base`, the panel's cache dir.
fn call_in(base: &Call, root: Option<&Path>, ci: usize, run: usize) -> Result<Call, String> {
    let Some(root) = root else {
        return Ok(base.clone());
    };
    let dir = root.join(format!("case{ci}-run{run}"));
    std::fs::create_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(Call {
        dir: Some(dir),
        ..base.clone()
    })
}

/// `claude --version`'s first line, or why there is none.
fn claude_version(claude: &str) -> String {
    match std::process::Command::new(claude).arg("--version").output() {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).lines().next().unwrap_or("").trim().into(),
        Ok(o) => format!("unknown ({})", o.status),
        Err(e) => format!("unknown ({e})"),
    }
}

/// What a call saw besides its prompt (#598): the same system prompt hash can
/// score apart on two machines when these differ.
#[derive(Debug, PartialEq)]
struct Fingerprint {
    claude: String,
    /// The calls' cwd: a hermetic run's root, each call a fresh folder under it.
    cwd: String,
    hermetic: bool,
    /// The setting sources the calls load: `None` is claude's default, all of them.
    setting_sources: Option<String>,
    /// The panel's `--effort`, from COCKPIT_PANEL_EFFORT (#623).
    effort: &'static str,
    /// HOME, XDG_CONFIG_HOME, XDG_CACHE_HOME and CLAUDE_CONFIG_DIR, `None` unset,
    /// then the panel call's own variables as the calls get them (#853).
    vars: Vec<(&'static str, Option<Var>)>,
}

/// A variable's value as the calls get it (#871). One that is not UTF-8 is
/// still set, and the spawn passes it on, so the record keeps its bytes.
#[derive(Debug, PartialEq)]
enum Var {
    Text(String),
    Bytes(Vec<u8>),
}

impl From<OsString> for Var {
    fn from(v: OsString) -> Var {
        v.into_string()
            .map_or_else(|v| Var::Bytes(v.as_encoded_bytes().to_vec()), Var::Text)
    }
}

impl From<&str> for Var {
    fn from(v: &str) -> Var {
        Var::Text(v.into())
    }
}

impl Var {
    /// The bytes in hex, two digits each, so no two values share a spelling.
    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// Text is a string as before; bytes are an object, which no text equals.
    fn json(&self) -> serde_json::Value {
        match self {
            Var::Text(s) => serde_json::json!(s),
            Var::Bytes(b) => serde_json::json!({ "bytes": Var::hex(b) }),
        }
    }
}

impl std::fmt::Display for Var {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Var::Text(s) => f.write_str(s),
            Var::Bytes(b) => write!(f, "(not UTF-8, bytes {})", Var::hex(b)),
        }
    }
}

const ENV_VARS: [&str; 4] = ["HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "CLAUDE_CONFIG_DIR"];

/// `hermetic` is what the calls get (see [`hand_off`]); `root` where they run, else
/// `dir`, which is `None` with no cache folder (#1597). A plain call loads what the
/// panel's own argv names (#623). `var` reads a variable as the spawn does, set
/// whatever its bytes (#871).
fn fingerprint<V: Into<OsString>>(
    claude: &str,
    hermetic: bool,
    root: Option<&Path>,
    dir: Option<&Path>,
    effort: Effort,
    var: impl Fn(&str) -> Option<V>,
) -> Fingerprint {
    let var = |k: &str| var(k).map(|v| Var::from(v.into()));
    let panel = Profile::TEXT.argv(effort);
    let at = panel.iter().position(|a| a == HERMETIC_FLAGS[0]);
    let panel_sources = at.and_then(|i| panel.get(i + 1));
    let cwd = match (root, dir) {
        (Some(r), _) => format!("{}/<case>-<run>", r.display()),
        (None, Some(d)) => d.display().to_string(),
        // each plain call is refused (#1597)
        (None, None) => "(no cache folder)".into(),
    };
    // a value the rig has reaches the calls as it is; Request sets the rest
    let call_env = cockpit_tui::panel::request::CALL_ENV
        .iter()
        .map(|(k, v)| (*k, var(k).or_else(|| Some(Var::from(*v)))));
    Fingerprint {
        claude: claude.into(),
        cwd,
        hermetic,
        setting_sources: if hermetic {
            Some(HERMETIC_FLAGS[1].into())
        } else {
            panel_sources.cloned()
        },
        effort: effort.as_str(),
        vars: ENV_VARS.iter().map(|k| (*k, var(k))).chain(call_env).collect(),
    }
}

impl Fingerprint {
    fn json(&self) -> serde_json::Value {
        let vars: serde_json::Map<String, serde_json::Value> = self
            .vars
            .iter()
            .map(|(k, v)| (k.to_string(), v.as_ref().map(Var::json).into()))
            .collect();
        serde_json::json!({
            "claude": self.claude, "cwd": self.cwd, "hermetic": self.hermetic,
            "setting_sources": self.setting_sources, "effort": self.effort, "vars": vars,
        })
    }
}

impl std::fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let memory = if self.setting_sources.as_deref() == Some("") {
            "user memory and settings off (--setting-sources \"\")"
        } else {
            "user memory and settings loaded"
        };
        write!(f, "claude {}; {memory}; effort {}; cwd {}", self.claude, self.effort, self.cwd)?;
        for (k, v) in &self.vars {
            match v {
                Some(v) => write!(f, "; {k}={v}")?,
                None => write!(f, "; {k}=(unset)")?,
            }
        }
        Ok(())
    }
}

/// The system prompt, the user prompt, the profile, the prompt hash and the flow
/// the panel itself sends for case `c` on `path`: [`panel_app`]'s call, then the
/// App's own picks.
fn panel_call(c: &Case, path: &str, explore: bool, source: Source) -> (String, String, Profile, String, Flow) {
    let a = panel_app(c, path, explore, source);
    let ((system, prompt, _), hash) = a.request_hashed().expect("the case's key starts a call");
    let flow = a.run.as_ref().expect("a call runs a flow").flow.clone();
    let profile = a.profile_for(&flow);
    (
        system,
        prompt,
        profile,
        hash.expect("a write's or an Explain's call carries its prompt hash"),
        flow,
    )
}

/// A case's `--- changes` list as the collector would have landed it (#1613): a
/// first look, with a repo key and a head only so the panel shows it
/// ([`Looks::shown`]), its items and touched folders the case's (#1635). Its
/// collector has no store, so no seen mark is written, and starts no collect
/// while the list is unseen.
fn landed(list: Changes) -> Looks {
    let list = Changes {
        key: Some("panel-eval".into()),
        head: Some("panel-eval".into()),
        ..list
    };
    Looks::landed(Collector::new(Gh::from_env(), None, Box::new(|| 0)), list)
}

/// The App the panel is for case `c` on `path`, with its call started: for a write
/// the Compose box and its Enter, for an Explain (#1405) the question box Explain opens
/// and its Enter, any `--- changes` list landed before it (#1613). The work folder
/// is `path`, from `source` (#1387): the envelope marks it not confirmed on an
/// agent's window when `source` is a guess.
fn panel_app(c: &Case, path: &str, explore: bool, source: Source) -> App {
    let cap = Capture {
        name: c.name.clone(),
        cmd: c.cmd.clone(),
        path: path.into(),
        work: WorkDir {
            dir: path.into(),
            source,
            ..Default::default()
        },
        screen: c.screen.clone(),
        repo: c.repo.as_str().into(),
        agent: cockpit_tui::data::agentid::claude_cmd(&c.cmd).then(|| c.agent.clone().unwrap_or_default()),
        label: None,
        history_keep: None,
    };
    let mut a = App::new("%0", cap);
    (a.view, a.out, a.explore) = (View::Compose, c.out, explore);
    // the basket as main reads it, the claude check by the window's command alone
    a.claude = cockpit_tui::basket::claude_cmd(&c.cmd);
    for (f, lines) in &c.refs {
        match Ref::new(Path::new(path).join(f), *lines, None) {
            Ok(r) => a.basket.push(r),
            Err(e) => {
                let kind = format!("is not staged: {}", ref_kind(&e));
                panic!("{}", ref_error(c, f, &format!(": {e} (not staged?)"), &kind))
            }
        }
    }
    // in by the time Explain heads for it, so its look-ahead starts no collect
    a.changes = c.changes.clone().map(landed);
    match c.flow {
        CaseFlow::Write => {
            (a.draft, a.cur) = (c.request.clone(), c.request.len());
            a.key(KeyEvent::from(KeyCode::Enter));
            if let Some(r) = a.run.as_mut() {
                // each question the panel asked used one of its rounds
                r.rounds = c.turns.iter().filter(|t| t.role == Role::Assistant).count();
                r.turns = c.turns.clone();
            }
        }
        CaseFlow::Explain => {
            // the box Explain's own question opens, back to the questions on esc
            let (text, cur, back) = (c.request.clone(), c.request.len(), Box::new(View::ExplainAsk { sel: 0 }));
            a.view = View::Input {
                kind: InputKind::Explain,
                text,
                cur,
                back,
            };
            a.key(KeyEvent::from(KeyCode::Enter));
        }
    }
    a
}

/// Where the `explore:` fixtures come from: the write cases' folder, and the
/// Explain cases' own (#1646), which has the Explain held-out files' readers, as a
/// fixture gives its case away.
struct Roots {
    write: PathBuf,
    explain: PathBuf,
}

impl Roots {
    /// The two folders under this crate.
    fn shipped() -> Roots {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        Roots {
            write: root.join("evals/panel/fixtures"),
            explain: root.join("evals/explain/fixtures"),
        }
    }

    /// The folder case `c`'s `explore:` names: under the Explain cases' folder for an
    /// Explain case (#1646), else under the write cases'. `None` when it names none.
    fn fixture(&self, c: &Case) -> Option<PathBuf> {
        let root = match c.flow {
            CaseFlow::Write => &self.write,
            CaseFlow::Explain => &self.explain,
        };
        c.explore.as_deref().map(|f| root.join(f))
    }
}

/// [`stage_from`] the shipped fixture folders.
fn stage(cases: &[Case]) -> Result<Option<PathBuf>, String> {
    stage_from(cases, &Roots::shipped())
}

/// `--check`'s fixture check (#1676): each case's `explore:` folder, found in `roots` as
/// [`stage_from`] finds it, is a folder. Nothing is staged. The error names the case's
/// line only: its fixture's name is case text when it is held out, and so is its id
/// when a held-out request opens a case (#825).
fn check_fixtures(cases: &[Case], roots: &Roots) -> Result<(), String> {
    let gone = |c: &&Case| roots.fixture(c).is_some_and(|p| !p.is_dir());
    match cases.iter().find(gone) {
        Some(c) => Err(format!("line {}: explore names no folder under fixtures/", c.line)),
        None => Ok(()),
    }
}

/// The fixtures the `explore:` cases name, copied from `roots` to a fresh temp dir of
/// the rig's own, so a model reading around finds nothing of this repo's; the files
/// of each case's refs (#365 child 5), which the basket needs to exist; and each
/// Explain case's repo (#1644), with its fixture from `roots.explain` when it names
/// one (#1646). A write case's fixture is copied once and shared, an Explain case's
/// into its own repo only. An Explain case whose path has a `..`
/// folder is refused before anything is made (#1652): its folder repeats the
/// path's folders, so a `..` would climb out of it. The error names the case,
/// never the path.
fn stage_from(cases: &[Case], roots: &Roots) -> Result<Option<PathBuf>, String> {
    let climbs = |c: &&Case| c.flow == CaseFlow::Explain && Path::new(&c.path).components().any(|p| p == Component::ParentDir);
    if let Some(c) = cases.iter().find(climbs) {
        return Err(format!("case {}: its path has a .. folder; refused", c.id));
    }
    let names: Vec<(&str, PathBuf)> = cases
        .iter()
        .filter(|c| c.flow == CaseFlow::Write)
        .filter_map(|c| Some((c.explore.as_deref()?, roots.fixture(c)?)))
        .collect();
    let explain = cases.iter().any(|c| c.flow == CaseFlow::Explain);
    if names.is_empty() && !explain && cases.iter().all(|c| c.refs.is_empty()) {
        return Ok(None);
    }
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("panel-eval-fixtures-{}-{n}", std::process::id()));
    std::fs::create_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    // removed on an error below, kept once all of it is staged
    let mut kept = Staged(Some(dir.clone()));
    for (n, from) in names {
        if !dir.join(n).exists() {
            copy_tree(&from, &dir.join(n)).map_err(|e| format!("fixture {n}: {e}"))?;
        }
    }
    for c in cases.iter().filter(|c| !c.refs.is_empty()) {
        stage_refs(c, Path::new(&pane_path(c, Some(&dir))))?;
    }
    for c in cases.iter().filter(|c| c.flow == CaseFlow::Explain) {
        let repo = pane_path(c, Some(&dir));
        if let Some(from) = roots.fixture(c) {
            stage_fixture(c, &from, Path::new(&repo))?;
        }
        empty_repo(c, Path::new(&repo))?;
    }
    Ok(kept.0.take())
}

/// An Explain case's fixture (#1646): `from` copied as the folder `to`, before its
/// repo is made there. `from` is one folder name under the Explain fixtures folder,
/// as the parser allows, and `to` the case's own folder under the stage. An error
/// names the case, never the fixture or the folder, both case text when it is held out.
fn stage_fixture(c: &Case, from: &Path, to: &Path) -> Result<(), String> {
    let fail = |e: std::io::Error| format!("case {}: its fixture could not be staged: {}", c.id, e.kind());
    std::fs::create_dir_all(to.parent().unwrap_or(to)).map_err(fail)?;
    copy_tree(from, to).map_err(fail)
}

/// An Explain case's folder (#1644): a git repo with no commit, its own toplevel, so
/// a call that reads the pane's repo reaches nothing above it. Its fixture's files,
/// when it has one, stay untracked (#1646). git runs with no
/// global or system config and none of the variables that could point it
/// elsewhere ([`REDIRECT`]). An error names the case, never the folder, whose
/// name is the case's path.
fn empty_repo(c: &Case, dir: &Path) -> Result<(), String> {
    let fail = |why: String| format!("case {}: its folder could not be staged: {why}", c.id);
    std::fs::create_dir_all(dir).map_err(|e| fail(e.kind().to_string()))?;
    let mut git = std::process::Command::new("git");
    for v in REDIRECT {
        git.env_remove(v);
    }
    let out = git
        .args(["-c", "init.defaultBranch=main", "init", "-q", "--template="])
        .arg(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| fail(format!("git: {}", e.kind())))?;
    if !out.status.success() {
        return Err(fail(format!("git init: {}", out.status)));
    }
    Ok(())
}

/// A refs case's files under `pane`, a few lines each. A fixture is shared by
/// every case that names it, so a ref inside one is a file it has, never made.
fn stage_refs(c: &Case, pane: &Path) -> Result<(), String> {
    let err = |f: &str, e: std::io::Error| {
        let kind = format!("could not be staged: {}", e.kind());
        ref_error(c, f, &format!(": {e}"), &kind)
    };
    std::fs::create_dir_all(pane).map_err(|e| err(".", e))?;
    for (f, lines) in &c.refs {
        let p = pane.join(f);
        if c.explore.is_some() && !f.starts_with("../") {
            if !p.is_file() {
                return Err(ref_error(c, f, " is not in its fixture", "is not in its fixture"));
            }
            continue;
        }
        let n = lines.map_or(3, |(_, b)| b);
        let body: String = (1..=n).map(|i| format!("// line {i}\n")).collect();
        std::fs::create_dir_all(p.parent().unwrap_or(pane)).map_err(|e| err(f, e))?;
        std::fs::write(&p, body).map_err(|e| err(f, e))?;
    }
    Ok(())
}

/// A failure to stage or read case `c`'s ref `f`: the case, the ref and `what`.
/// A held-out case's ref path is case text (#796), and `what` may hold it or
/// the pane's path: its message is the case and `kind`, the kind of failure.
fn ref_error(c: &Case, f: &str, what: &str, kind: &str) -> String {
    if c.holdout {
        format!("case {}: a ref {kind}", c.id)
    } else {
        format!("case {}: ref {f}{what}", c.id)
    }
}

/// A [`RefError`]'s kind, without the path its message holds.
fn ref_kind(e: &RefError) -> String {
    match e {
        RefError::NotFound(_) => "not found".into(),
        RefError::Io(_, k) => k.to_string(),
        RefError::Lines(..) => "bad line range".into(),
        _ => "cannot resolve".into(),
    }
}

/// The pane's folder for case `c`: for an Explain case, a folder of its own under the
/// stage that ends in its window's path, each of the path's folder names in order
/// (#1652), so the work folder its request names keeps the path's form and the call
/// reads nothing of the runner's (#1644), and its fixture, when it names one, is in
/// that folder (#1646); a write case's fixture copy when it explores; for a case with
/// refs, a folder of its own under the stage, named as its window's path ends, so the
/// refs are files; else the window's path as written.
fn pane_path(c: &Case, staged: Option<&Path>) -> String {
    match (&c.explore, staged) {
        (_, Some(d)) if c.flow == CaseFlow::Explain => {
            let mut dir = d.join(format!("case-{}", c.id));
            // stage() refused a `..`; the root and a `.` name no folder
            dir.extend(Path::new(&c.path).components().filter(|p| matches!(p, Component::Normal(_))));
            dir.display().to_string()
        }
        (Some(f), Some(d)) => d.join(f).display().to_string(),
        (None, Some(d)) if !c.refs.is_empty() => {
            let name = Path::new(&c.path)
                .file_name()
                .map_or("pane".into(), |n| n.to_string_lossy().into_owned());
            d.join(format!("case-{}", c.id)).join(name).display().to_string()
        }
        _ => c.path.clone(),
    }
}

/// Files and folders only: a fixture has no links.
fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let t = e.file_type()?;
        if t.is_dir() {
            copy_tree(&e.path(), &to.join(e.file_name()))?;
        } else if t.is_file() {
            std::fs::copy(e.path(), to.join(e.file_name()))?;
        }
    }
    Ok(())
}

/// The panel's config folder, by `store::xdg_dir` as `prompts::load` finds it; `None` with
/// no config folder, where no override is read (#1597).
fn config_home() -> Option<PathBuf> {
    let var = |k| std::env::var(k).ok();
    cockpit_tui::store::xdg_dir(var("XDG_CONFIG_HOME").as_deref(), var("HOME").as_deref(), ".config")
}

/// One run's row of an `--out` file: what `--compare` reads.
#[derive(Clone, Debug, Default, PartialEq)]
struct Row {
    id: String,
    expect: String,
    /// `None` for a failed call.
    pass: Option<bool>,
    /// The system prompt's hash; "" in a file written before it was recorded.
    system: String,
    /// The hash of write.txt and its examples as loaded; "" in an older file.
    prompt: String,
    cost_usd: Option<f64>,
    ms: Option<u64>,
    /// The files an exploring call read; `None` for a text call or an older file.
    files_read: Option<usize>,
    /// The row's `env` (#598) less its cwd, which names a pid; `None` in a file
    /// written before it was recorded.
    env: Option<serde_json::Value>,
}

/// The rows of an `--out` file; `name` heads each error.
fn read_rows(name: &str, text: &str) -> Result<Vec<Row>, String> {
    let mut rows = vec![];
    for (n, line) in text.lines().enumerate().filter(|(_, l)| !l.trim().is_empty()) {
        let err = |m: &str| format!("{name}:{}: {m}", n + 1);
        let v: serde_json::Value = serde_json::from_str(line).map_err(|e| err(&e.to_string()))?;
        let id = v["id"].as_str().ok_or_else(|| err("no id"))?;
        let pass = match &v["pass"] {
            serde_json::Value::Null => None,
            p => Some(p.as_bool().ok_or_else(|| err("pass is true, false or null"))?),
        };
        let text = |k: &str| v[k].as_str().unwrap_or_default().to_string();
        rows.push(Row {
            id: id.into(),
            expect: text("expect"),
            pass,
            system: text("system"),
            prompt: text("prompt"),
            cost_usd: v["cost_usd"].as_f64(),
            ms: v["ms"].as_u64(),
            // a held-out row keeps only the count (#792)
            files_read: v["files_read"]
                .as_array()
                .map(Vec::len)
                .or(v["files_read_n"].as_u64().map(|n| n as usize)),
            env: v["env"].as_object().map(|e| {
                let mut e = e.clone();
                e.remove("cwd");
                serde_json::Value::Object(e)
            }),
        });
    }
    if rows.is_empty() {
        return Err(format!("{name}: no rows"));
    }
    Ok(rows)
}

/// One case side by side: (passed, graded, failed calls) in A and in B, `None`
/// where that file has no row for it.
#[derive(Debug, PartialEq)]
struct Cmp {
    id: String,
    expect: String,
    a: Option<(usize, usize, usize)>,
    b: Option<(usize, usize, usize)>,
}

impl Cmp {
    /// Up or down by pass rate over graded runs; `None` when it held, or a side has no graded run.
    fn moved(&self) -> Option<std::cmp::Ordering> {
        let ((ka, na, _), (kb, nb, _)) = (self.a?, self.b?);
        if na == 0 || nb == 0 {
            return None;
        }
        // kb/nb against ka/na, crosswise so 3/3 and 2/2 are equal.
        Some((kb * na).cmp(&(ka * nb))).filter(|o| o.is_ne())
    }
}

/// The distinct system prompt hashes of a file's rows, in first-seen order.
fn prompts_of(rows: &[Row]) -> Vec<&str> {
    let mut hs: Vec<&str> = vec![];
    for h in rows.iter().map(|r| r.system.as_str()).filter(|h| !h.is_empty()) {
        if !hs.contains(&h) {
            hs.push(h);
        }
    }
    hs
}

/// The distinct environments of a file's rows, in first-seen order; `None` for
/// rows that recorded none.
fn envs_of(rows: &[Row]) -> Vec<Option<&serde_json::Value>> {
    let mut es = vec![];
    for e in rows.iter().map(|r| r.env.as_ref()) {
        if !es.contains(&e) {
            es.push(e);
        }
    }
    es
}

/// The two sides ran in different environments: worth a warning, as cost and
/// pass rates may differ for that alone.
fn envs_differ(a: &[Row], b: &[Row]) -> bool {
    envs_of(a) != envs_of(b)
}

/// A side's (passed, graded, failed calls) for one case.
type Side = (usize, usize, usize);

/// pass^all of A and of B over the same cases: those both sides graded on every run.
fn paired_pass_all(cmp: &[Cmp]) -> (Of, Of) {
    let whole = |s: Option<(usize, usize, usize)>| s.filter(|(_, n, err)| *n > 0 && *err == 0);
    let both: Vec<_> = cmp.iter().filter_map(|c| Some((whole(c.a)?, whole(c.b)?))).collect();
    let side = |pick: fn(&(Side, Side)) -> Side| pass_all(&both.iter().map(pick).collect::<Vec<_>>());
    (side(|p| p.0), side(|p| p.1))
}

/// Per case, in A's order and then B's own.
fn compare(a: &[Row], b: &[Row]) -> Vec<Cmp> {
    let side = |rows: &[Row], id: &str| {
        let mine: Vec<&Row> = rows.iter().filter(|r| r.id == id).collect();
        let err = mine.iter().filter(|r| r.pass.is_none()).count();
        let ok = mine.iter().filter(|r| r.pass == Some(true)).count();
        (!mine.is_empty()).then_some((ok, mine.len() - err, err))
    };
    let mut out: Vec<Cmp> = vec![];
    for r in a.iter().chain(b) {
        if !out.iter().any(|c| c.id == r.id) {
            out.push(Cmp {
                id: r.id.clone(),
                expect: r.expect.clone(),
                a: side(a, &r.id),
                b: side(b, &r.id),
            });
        }
    }
    out
}

/// Two `--out` files side by side: per-case pass counts, the cases that moved,
/// and pass^all for each. Paired by case id, so a case's own flakiness shows.
fn print_compare(sides: &[(&PathBuf, &[Row]); 2]) {
    let cmp = compare(sides[0].1, sides[1].1);
    let cell = |s: Option<(usize, usize, usize)>| match s {
        None => "-".to_string(),
        Some((ok, n, 0)) => format!("{ok}/{n}"),
        Some((ok, n, err)) => format!("{ok}/{n} +{err}err"),
    };
    println!("{:<24} {:<6} {:<10} {:<10} moved", "case", "want", "A", "B");
    for c in &cmp {
        let m = match c.moved() {
            Some(std::cmp::Ordering::Greater) => "up",
            Some(_) => "down",
            None => "",
        };
        println!("{:<24} {:<6} {:<10} {:<10} {m}", c.id, c.expect, cell(c.a), cell(c.b));
    }
    println!();
    for (tag, (p, rows)) in ["A", "B"].iter().zip(sides) {
        let hs = prompts_of(rows);
        let per: Vec<_> = cmp.iter().filter_map(|c| if *tag == "A" { c.a } else { c.b }).collect();
        println!("{tag}  {} ({} rows; system prompt {})", p.display(), rows.len(), hs.join(" "));
        println!("   pass^all  {}  unpaired: this side's own cases", pct_ci(pass_all(&per)));
        let costs: Vec<Option<f64>> = rows.iter().map(|r| r.cost_usd).collect();
        if let Some(l) = cost_line(&costs, false) {
            println!("   cost      {l}");
        }
        if let Some(l) = latency_line(rows) {
            println!("   latency   {l}");
        }
        if let Some(l) = reads_line(rows) {
            println!("   read      {l}");
        }
        for e in envs_of(rows) {
            println!("   env       {}", e.map_or("not recorded (before #598)".into(), |e| e.to_string()));
        }
    }
    if envs_differ(sides[0].1, sides[1].1) {
        println!("warning: A and B ran in different environments (env above): cost and pass rates may differ for that alone");
    }
    let (pa, pb) = paired_pass_all(&cmp);
    println!(
        "paired    pass^all over the {} cases both graded in full: A {}  B {}",
        pa.1,
        pct(pa),
        pct(pb)
    );
    let names = |o: std::cmp::Ordering| {
        cmp.iter()
            .filter(|c| c.moved() == Some(o))
            .map(|c| c.id.as_str())
            .collect::<Vec<_>>()
    };
    let (up, down) = (names(std::cmp::Ordering::Greater), names(std::cmp::Ordering::Less));
    println!("moved     {} up: {}", up.len(), up.join(", "));
    println!("          {} down: {}", down.len(), down.join(", "));
    let only = |f: &dyn Fn(&Cmp) -> bool| {
        let ids: Vec<&str> = cmp.iter().filter(|c| f(c)).map(|c| c.id.as_str()).collect();
        ids.join(", ")
    };
    let (oa, ob) = (only(&|c| c.b.is_none()), only(&|c| c.a.is_none()));
    if !oa.is_empty() || !ob.is_empty() {
        println!("only in A: {oa}; only in B: {ob}");
    }
}

/// Why a call's json is no answer when it holds no result event: the one
/// reason both readers of [`result_event`] give.
const NOT_CLAUDE_JSON: &str = "not a claude json result";

/// What a judge calls a result claude marked as an error, the one class that
/// never carries the result's text (#1714): [`JsonError::class`] and the yes or
/// no judges' reader both name it so (#2297).
const ERROR_RESULT: &str = "an error result";

/// The result event of `claude -p --output-format json`: an object whose
/// `type` is `result`, or an array's (`--verbose`) last such. `None` for text
/// that is not json, `Some(None)` for json that holds no result event.
fn result_event(out: &str) -> Option<Option<serde_json::Value>> {
    use serde_json::Value;
    match serde_json::from_str::<Value>(out.trim()) {
        Ok(Value::Array(a)) => Some(a.into_iter().rev().find(|e| e["type"] == "result")),
        Ok(v @ Value::Object(_)) => Some((v["type"] == "result").then_some(v)),
        _ => None,
    }
}

/// The reply text inside `claude -p --output-format json`, and what it spent
/// ([`result_event`]; [`spent`], the panel's one rule for a result's cost and
/// tokens). Text that is not json is the reply as it stands (a stand-in claude).
/// Json with no string result, an empty one or one marked `is_error` is a failed
/// call ([`JsonError`]): grading it would find tags in the json.
fn unwrap_json(out: &str) -> Result<(String, Spent), JsonError> {
    let v = match result_event(out) {
        None => return Ok((out.to_string(), Spent::default())),
        Some(None) => return Err(JsonError::NotClaudeJson),
        Some(Some(v)) => v,
    };
    let result = v["result"].as_str();
    let subtype = v["subtype"].as_str();
    if v["is_error"] == true {
        return Err(JsonError::IsError(result.or(subtype).unwrap_or(ERROR_RESULT).into()));
    }
    let text = match result {
        Some(t) if t.trim().is_empty() => return Err(JsonError::NoAnswer),
        Some(t) => t,
        None => return Err(subtype.map_or(JsonError::NotClaudeJson, |s| JsonError::Subtype(s.into()))),
    };
    Ok((text.to_string(), spent(&v)))
}

/// Why [`unwrap_json`] found no reply, by kind. Its text is the result's own
/// for an error result, which may quote the input, and fixed words or claude's
/// subtype name for every other kind.
#[derive(Debug)]
enum JsonError {
    /// marked `is_error`: its result text, else its subtype, else [`ERROR_RESULT`]
    IsError(String),
    /// a result that is empty or only white space
    NoAnswer,
    /// json that holds no result event, or a result that is no string and has no subtype
    NotClaudeJson,
    /// a result with no text and a subtype, such as `error_max_turns`
    Subtype(String),
}

impl std::fmt::Display for JsonError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            JsonError::IsError(t) | JsonError::Subtype(t) => f.write_str(t),
            JsonError::NoAnswer => f.write_str("no answer"),
            JsonError::NotClaudeJson => f.write_str(NOT_CLAUDE_JSON),
        }
    }
}

impl JsonError {
    /// The error as a judge call names it (#2289): its kind's own words, and
    /// for an error result [`ERROR_RESULT`], never the result's text (#1714).
    fn class(&self) -> String {
        match self {
            JsonError::IsError(_) => ERROR_RESULT.into(),
            JsonError::NoAnswer | JsonError::NotClaudeJson | JsonError::Subtype(_) => self.to_string(),
        }
    }
}

/// Mean and median call time over the rows that recorded one.
fn latency_line(rows: &[Row]) -> Option<String> {
    let mut ms: Vec<u64> = rows.iter().filter_map(|r| r.ms).collect();
    if ms.is_empty() {
        return None;
    }
    ms.sort_unstable();
    let mean = ms.iter().sum::<u64>() as f64 / ms.len() as f64 / 1000.0;
    let median = ms[ms.len() / 2] as f64 / 1000.0;
    Some(format!("{mean:.1} s mean, {median:.1} s median over {} calls", ms.len()))
}

/// Files read per exploring call, over the rows that recorded them.
fn reads_line(rows: &[Row]) -> Option<String> {
    let n: Vec<usize> = rows.iter().filter_map(|r| r.files_read).collect();
    let max = *n.iter().max()?;
    let mean = n.iter().sum::<usize>() as f64 / n.len() as f64;
    Some(format!("{mean:.1} files mean, {max} at most, over {} calls", n.len()))
}

/// The cost line: total and mean over the calls that reported one.
/// `wrapped`: the rig asked claude for json, so a run with no cost says so.
fn cost_line(costs: &[Option<f64>], wrapped: bool) -> Option<String> {
    let have: Vec<f64> = costs.iter().flatten().copied().collect();
    if have.is_empty() {
        let n = costs.len();
        return (wrapped && n > 0).then(|| format!("none reported by {n} calls: claude's json carried no total_cost_usd"));
    }
    let total: f64 = have.iter().sum();
    let mut line = format!(
        "${total:.4} total, ${:.4} mean over {} calls",
        total / have.len() as f64,
        have.len()
    );
    let none = costs.len() - have.len();
    if none > 0 {
        line.push_str(&format!(", {none} without a cost"));
    }
    Some(line)
}

/// The override files a call of `flow` can read, as the panel's prompts group them
/// ([`prompts::WRITE_FILES`], [`prompts::EXPLAIN_FILES`]).
fn prompt_files(flow: CaseFlow) -> &'static [&'static str] {
    match flow {
        CaseFlow::Write => prompts::WRITE_FILES,
        CaseFlow::Explain => prompts::EXPLAIN_FILES,
    }
}

/// Where a run's prompts came from (#1721): each override file under `base` that a call
/// of one of `flows` can read ([`prompt_files`]), or the binary. An override that
/// cannot be read is named: the panel sends the shipped text.
fn prompt_source(base: &Path, flows: &[CaseFlow]) -> String {
    let mut stems: Vec<&str> = vec![];
    for s in flows.iter().flat_map(|f| prompt_files(*f)) {
        if !stems.contains(s) {
            stems.push(s);
        }
    }
    let mut from = vec![];
    for name in stems {
        let p = base.join("tmux-cockpit/prompts").join(format!("{name}.txt"));
        match std::fs::read_to_string(&p) {
            Ok(_) => from.push(p.display().to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => from.push(format!("{} unreadable ({e}), shipped sent", p.display())),
        }
    }
    if from.is_empty() { "shipped".into() } else { from.join(", ") }
}

/// The call's system prompt and prompt hash: with `--router-prompt`, its text
/// and [`files_hash`](prompts::files_hash) of it in place of the write prompt's (#789).
fn routed(router: Option<&(PathBuf, String)>, system: String, files: String) -> (String, String) {
    match router {
        Some((_, text)) => (text.clone(), prompts::files_hash(&[text])),
        None => (system, files),
    }
}

/// Where a run's system prompt came from: the `--router-prompt` file, or
/// [`prompt_source`] for the flows `cases` hold.
fn prompt_from(o: &Opts, cases: &[Case]) -> String {
    let flows: Vec<CaseFlow> = cases.iter().map(|c| c.flow).collect();
    match &o.router {
        Some((p, _)) => format!("{} (--router-prompt)", p.display()),
        None => config_home().map_or_else(|| "shipped".into(), |c| prompt_source(&c, &flows)),
    }
}

/// The ids whose rows carry more than one prompt hash. A row with none, from an
/// older file, counts as one more value when another row of its case has one.
fn mixed_prompts(rows: &[Row]) -> Vec<String> {
    let mut ids: Vec<String> = vec![];
    for r in rows {
        let two = rows.iter().any(|o| o.id == r.id && o.prompt != r.prompt);
        if two && !ids.contains(&r.id) {
            ids.push(r.id.clone());
        }
    }
    ids
}

/// `--compare`'s refusal: each case whose rows on one side carry two prompt
/// hashes, with its side's file and those hashes (`none` for a row without one).
fn mixed_error(sides: &[(&PathBuf, &Vec<Row>)]) -> Option<String> {
    let named = |p: &PathBuf, rows: &[Row], id: String| {
        let mut hs: Vec<&str> = vec![];
        for r in rows.iter().filter(|r| r.id == id) {
            let h = if r.prompt.is_empty() { "none" } else { r.prompt.as_str() };
            if !hs.contains(&h) {
                hs.push(h);
            }
        }
        format!("{id} in {} ({})", p.display(), hs.join(", "))
    };
    let mixed: Vec<String> = sides
        .iter()
        .flat_map(|(p, rows)| mixed_prompts(rows).into_iter().map(|id| named(p, rows, id)))
        .collect();
    let all = mixed.join(", ");
    let why = "--allow-mixed pairs them anyway";
    (!mixed.is_empty()).then(|| format!("rows with two prompt hashes for one case: {all}; {why}"))
}

/// `--calibrate`: the reply judge on a labelled file, on [`Opts::reply_model`].
fn calibrate(file: &Path, o: &Opts) -> Result<(), String> {
    judge::calibrate(file, o.reply_model(), o.split, o.jobs, o.out.as_deref())
}

/// Calibrates the `@purpose` judge on a fixture: each row's verdict from the
/// cache next to the ledger or one call, then agreement, false accepts and
/// misses, and whether the fallback may be used. The spend goes to the ledger.
fn purpose_calibrate(file: &Path, o: &Opts) -> Result<(), String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let rows = purpose::read_fixture(&text)?;
    let claude = cockpit_tui::panel::request::claude_path();
    let ledger = ledger_path(o)?;
    let mut cache = purpose::Cache::open(&ledger.with_file_name("purpose-cache.tsv"));
    let qs: Vec<String> = rows.iter().map(|(q, _)| q.clone()).collect();
    let model = o.reply_model();
    let (verdicts, usd) = purpose::judge_all(&claude, model, &qs, o.jobs, &mut cache);
    let c = purpose::tally(&rows, &verdicts);
    println!("purpose judge {model} on {} rows, rubric {}", rows.len(), purpose::rubric_hash());
    println!("agreement       {}/{} judged, {} failed calls", c.agree, c.judged, c.failed);
    println!("false accepts   {}/{} 0-rows", c.false_accepts.0, c.false_accepts.1);
    println!("misses          {}/{} 1-rows", c.misses.0, c.misses.1);
    println!("fallback        {}", if purpose::usable(&c) { "usable" } else { "not usable" });
    println!("cost            ${usd:.4}");
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    ledger_append(&ledger, &ledger_row(secs, "purpose-calibrate", rows.len(), 1, usd, model))
        .map_err(|e| format!("ledger {}: {e}", ledger.display()))?;
    for ((q, want), got) in rows.iter().zip(&verdicts) {
        if got.is_some_and(|g| g != *want) {
            println!("DISAGREE want {} judge {}  {q}", u8::from(*want), u8::from(got.unwrap_or(false)));
        }
    }
    Ok(())
}

/// `--overlap` (#710) on the prompt files under the crate's root `root`: the
/// exit code of [`overlap_check`], or 2 when it could not run.
fn overlap_main(o: &Opts, root: &Path) -> i32 {
    overlap_check(o, root).unwrap_or_else(|e| {
        eprintln!("panel_eval: --overlap: {e}");
        2
    })
}

/// The text sections of `c` the overlap check reads, by name: each rendered
/// from the parsed case, conversation turns as `user:` and `assistant:` lines,
/// refs as `path`, `path:a` or `path:a-b`, the agent's doing and asked lines,
/// the changes as the panel lists them. The window key, the grading keys and
/// the agent's state and model describe no scenario and stay out.
fn overlap_sections(c: &Case) -> [(&'static str, String); 7] {
    let turns: Vec<String> = c
        .turns
        .iter()
        .map(|t| match t.role {
            Role::User => format!("user: {}", t.text),
            Role::Assistant => format!("assistant: {}", t.text),
        })
        .collect();
    let refs: Vec<String> = c
        .refs
        .iter()
        .map(|(path, lines)| match lines {
            None => path.clone(),
            Some((a, b)) if a == b => format!("{path}:{a}"),
            Some((a, b)) => format!("{path}:{a}-{b}"),
        })
        .collect();
    let agent = c.agent.as_ref().map_or(String::new(), |a| {
        let facts = [("doing", &a.doing), ("asked", &a.asked)];
        let held = facts.iter().filter(|(_, v)| !v.is_empty());
        held.map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>().join("\n")
    });
    let changes = c.changes.as_ref().map_or(String::new(), |ch| ch.lines().join("\n"));
    [
        ("screen", c.screen.clone()),
        ("repo", c.repo.clone()),
        ("conversation", turns.join("\n")),
        ("refs", refs.join("\n")),
        ("agent", agent),
        ("changes", changes),
        ("request", c.request.clone()),
    ]
}

/// A case as the overlap judge reads it: its [`overlap_sections`], through
/// [`overlap::case`].
fn overlap_case(c: &Case) -> String {
    let sections = overlap_sections(c);
    overlap::case(&sections.iter().map(|(name, text)| (*name, text.as_str())).collect::<Vec<_>>())
}

/// The copied-span check (#1798), beside the judge: prints a `COPY` record,
/// the case id and the line, never the case's text, for each changed line
/// that copies a held-out case ([`overlap::copies`]), and returns how many.
/// The known text is the lines of the prompt files under `root` but the
/// changed ones, and the tune cases' sections.
fn copy_check(lines: &[String], cases: &[Case], tune: &[Case], root: &Path) -> Result<usize, String> {
    let text = |c: &Case| overlap_sections(c).map(|(_, t)| t);
    let tune: Vec<String> = tune.iter().flat_map(text).collect();
    let known = overlap::known(&prompt_texts(root)?, lines, &tune);
    let held: Vec<overlap::Spans> = cases
        .iter()
        .map(|c| overlap::Spans::of(text(c).iter().map(String::as_str)))
        .collect();
    let mut n = 0;
    for l in lines {
        let line = overlap::Spans::of([l.as_str()]);
        for (c, case) in cases.iter().zip(&held) {
            if overlap::copies(&line, case, &known) {
                n += 1;
                println!("COPY\t{}\t{l}", c.id);
            }
        }
    }
    Ok(n)
}

/// The text of each prompt file under the crate's root `root`: each file git
/// tracks in `tui/prompts` ([`prompt_git`]), so an untracked or ignored file,
/// an editor's swap file say, is none. A file that cannot be read is an error
/// that names it.
fn prompt_texts(root: &Path) -> Result<Vec<String>, String> {
    use std::os::unix::ffi::OsStrExt;
    let listed = prompt_git(root, &["ls-files", "-z"])?;
    let mut texts = vec![];
    for f in listed.split(|b| *b == 0).filter(|f| !f.is_empty()) {
        let p = root.join(OsStr::from_bytes(f));
        texts.push(std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?);
    }
    Ok(texts)
}

/// Runs the [`copy_check`], then asks the judge whether each changed prompt
/// line paraphrases a held-out case, read as [`overlap_case`] gives it. Prints
/// a `FLAG` record per flagged pair, with the case id and the line, never the
/// case's text, then an `overlap` record of counts. Returns 1 when a pair is
/// copied, flagged or left unchecked by a failed call.
fn overlap_check(o: &Opts, root: &Path) -> Result<i32, String> {
    let read = |p: &Path| std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()));
    // the tune cases before `--only`: it narrows the cases checked, never the known text
    let (mut cases, tune): (Vec<Case>, Vec<Case>) = load(&o.cases, o.blind.as_deref())?.cases.into_iter().partition(|c| c.holdout);
    pick(&mut cases, o);
    let lines = match &o.from_to {
        Some((from, to)) => overlap::new_lines(&read(from)?, &read(to)?),
        None => overlap::added_lines(&prompt_diff(root, &o.base)?),
    };
    let claude = cockpit_tui::panel::request::claude_path();
    let ledger = ledger_path(o)?;
    if cases.is_empty() && !lines.is_empty() {
        return Err(format!("{} changed lines and no held-out case to check them against", lines.len()));
    }
    let copied = copy_check(&lines, &cases, &tune, root)?;
    let mut cache = overlap::Cache::open(&ledger.with_file_name("overlap-cache.tsv"), &overlap::framed_question());
    let texts: Vec<String> = cases.iter().map(overlap_case).collect();
    let pairs: Vec<(&str, &str)> = lines
        .iter()
        .flat_map(|l| texts.iter().map(move |t| (l.as_str(), t.as_str())))
        .collect();
    let model = o.overlap_model();
    let r = overlap::judge_all(&claude, model, &pairs, o.jobs, &mut cache);
    let mut flagged = 0;
    for (i, v) in r.verdicts.iter().enumerate() {
        if *v == Some(true) {
            flagged += 1;
            println!("FLAG\t{}\t{}", cases[i % cases.len()].id, lines[i / cases.len()]);
        }
    }
    let failed = r.failed.len();
    println!(
        "overlap\tcopied={copied}\tflagged={flagged}\tpairs={}\tlines={}\tcases={}\tcached={}\tfailed={failed}\tusd={:.4}\tmodel={}\tquestion={}",
        pairs.len(),
        lines.len(),
        cases.len(),
        r.cached,
        r.usd,
        model,
        overlap::question_hash()
    );
    if r.cached < pairs.len() {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let row = ledger_row(secs, "overlap", cases.len(), 1, r.usd, model);
        if let Err(e) = ledger_append(&ledger, &row) {
            eprintln!("panel_eval: ledger {}: {e}", ledger.display());
        }
    }
    if failed > 0 {
        let mut why = r.failed.clone();
        why.sort();
        why.dedup();
        eprintln!("panel_eval: --overlap: {failed} pairs unchecked: {}", why.join("; "));
    }
    Ok(i32::from(copied + flagged + failed > 0))
}

/// What `git diff BASE` changes in the prompt files ([`prompt_git`]) under the
/// crate's root `root`, the working tree against `base`, with no context lines.
/// That diff holds tracked files alone, so a prompt file git does not track yet
/// (`ls-files --others --exclude-standard`) is an error that names it (#1802):
/// none of its lines would reach a check. An ignored file, a swap file say, is
/// no prompt file ([`prompt_texts`]).
fn prompt_diff(root: &Path, base: &str) -> Result<String, String> {
    let others = prompt_git(root, &["ls-files", "-z", "--others", "--exclude-standard"])?;
    let untracked: Vec<_> = others
        .split(|b| *b == 0)
        .filter(|f| !f.is_empty())
        .map(String::from_utf8_lossy)
        .collect();
    if !untracked.is_empty() {
        let (its, it) = if untracked.len() == 1 { ("its", "it") } else { ("their", "them") };
        return Err(format!(
            "git does not track {}: {its} lines are in no diff; git add {it}",
            untracked.join(", ")
        ));
    }
    let diff = prompt_git(root, &["diff", "--no-color", "--no-ext-diff", "--no-textconv", "-U0", base])?;
    Ok(String::from_utf8_lossy(&diff).into_owned())
}

/// git in the crate's root `root`, run with `args` on the prompt files: the
/// files git tracks in `tui/prompts`, the one place that names the folder.
/// `--overlap`'s diff and the copied-span check's known text both go through
/// it, so the two read the same files. git runs with none of the variables
/// that point it at another repo ([`REDIRECT`], #2285). A git that fails is an
/// error.
fn prompt_git(root: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let mut git = std::process::Command::new("git");
    for v in REDIRECT {
        git.env_remove(v);
    }
    let o = git
        .arg("-C")
        .arg(root)
        .args(args)
        .args(["--", "prompts"])
        .output()
        .map_err(|e| format!("git: {e}"))?;
    if !o.status.success() {
        return Err(format!("git {}: {}", args.join(" "), String::from_utf8_lossy(&o.stderr).trim()));
    }
    Ok(o.stdout)
}

/// Where a run's cost goes: `--ledger`, else `cost.tsv` next to `--out`, else
/// `panel-eval-cost.tsv` in `store::state_root`. With no
/// state folder either, an error: the run is refused before any call (#1597).
fn ledger_path(o: &Opts) -> Result<PathBuf, String> {
    if let Some(l) = &o.ledger {
        return Ok(l.clone());
    }
    if let Some(out) = &o.out {
        return Ok(out.with_file_name("cost.tsv"));
    }
    let var = |k| std::env::var(k).ok();
    let state = cockpit_tui::store::state_root(var("XDG_STATE_HOME").as_deref(), var("HOME").as_deref());
    let why = "no folder for the cost ledger: HOME and XDG_STATE_HOME are unset or relative; pass --ledger or --out";
    Ok(state.ok_or(why)?.join("panel-eval-cost.tsv"))
}

/// One cost ledger line: unix time, the `--out` label, cases, runs, dollars, prompt hash.
fn ledger_row(secs: u64, label: &str, cases: usize, runs: usize, total: f64, prompt: &str) -> String {
    format!("{secs}\t{label}\t{cases}\t{runs}\t{total:.4}\t{prompt}")
}

/// Appends `line` to the ledger at `path`, with a header when the file is new.
fn ledger_append(path: &Path, line: &str) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let new = !path.exists();
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    if new {
        writeln!(f, "time\tout\tcases\truns\tusd\tprompt")?;
    }
    writeln!(f, "{line}")
}

/// `n` of `d`, and what a summary line counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Of(usize, usize);

#[derive(Debug, Default, PartialEq)]
struct Tally {
    passed: Of,
    holdout: Of,
    either_asked: Of,
    must_not_hit: Of,
    asked_when_due: Of,
    on_target: Of,
    /// Asking as a classifier, over ask and write cases (either is neither):
    /// asked on a write case, and did not ask on an ask case.
    fpr: Of,
    fnr: Of,
    facts: Of,
    refused: usize,
    errors: usize,
    /// Per case: passed, graded, failed calls.
    per_case: Vec<(usize, usize, usize)>,
}

/// Graded runs only, but for `errors` and the per-case failed calls: a call
/// that never answered says nothing about the prompt.
fn tally(cases: &[Case], done: &[(usize, u128, Option<Grade>)]) -> Tally {
    let graded: Vec<(&Case, &Grade)> = done.iter().filter_map(|(c, _, g)| g.as_ref().map(|g| (&cases[*c], g))).collect();
    let of = |f: &dyn Fn(&Case, &Grade) -> bool, keep: &dyn Fn(&Case, &Grade) -> bool| {
        let pick: Vec<_> = graded.iter().filter(|(c, g)| keep(c, g)).collect();
        Of(pick.iter().filter(|(c, g)| f(c, g)).count(), pick.len())
    };
    let all = |_: &Case, _: &Grade| true;
    let pass = |_: &Case, g: &Grade| g.pass;
    let asked = |_: &Case, g: &Grade| g.asked;
    let is = |e: Expect| move |c: &Case, _: &Grade| c.expect == e;
    let wrote: Vec<_> = graded
        .iter()
        .filter(|(c, g)| c.expect == Expect::Write && !g.asked && !g.refused)
        .collect();
    let need: usize = wrote.iter().map(|(c, _)| c.must.len()).sum();
    let lack: usize = wrote.iter().map(|(_, g)| g.missing.len()).sum();
    Tally {
        passed: of(&pass, &all),
        holdout: of(&pass, &|c, _| c.holdout),
        either_asked: of(&asked, &is(Expect::Either)),
        must_not_hit: of(&|_, g| !g.forbidden.is_empty(), &|c, _| !c.must_not.is_empty()),
        asked_when_due: of(&asked, &is(Expect::Ask)),
        on_target: of(&|_, g| g.asked && g.on_target, &is(Expect::Ask)),
        fpr: of(&asked, &is(Expect::Write)),
        fnr: of(&|_, g| !g.asked, &is(Expect::Ask)),
        facts: Of(need - lack, need),
        refused: graded.iter().filter(|(_, g)| g.refused).count(),
        errors: done.iter().filter(|(_, _, g)| g.is_none()).count(),
        per_case: (0..cases.len())
            .map(|i| {
                let mine: Vec<_> = done.iter().filter(|(c, _, _)| *c == i).collect();
                let ok = mine.iter().filter(|(_, _, g)| g.as_ref().is_some_and(|g| g.pass)).count();
                let err = mine.iter().filter(|(_, _, g)| g.is_none()).count();
                (ok, mine.len() - err, err)
            })
            .collect(),
    }
}

/// The Wilson score interval at 95% for `k` passes of `n`; `None` for no
/// trials or more passes than trials.
fn wilson(k: usize, n: usize) -> Option<(f64, f64)> {
    if n == 0 || k > n {
        return None;
    }
    let (z, n, p) = (1.959_964, n as f64, k as f64 / n as f64);
    let z2 = z * z;
    let mid = (p + z2 / (2.0 * n)) / (1.0 + z2 / n);
    let half = z / (1.0 + z2 / n) * (p * (1.0 - p) / n + z2 / (4.0 * n * n)).sqrt();
    Some(((mid - half).max(0.0), (mid + half).min(1.0)))
}

/// Cases whose every run passed, of the cases whose every run was graded: a
/// failed call leaves the case out rather than counting against the prompt.
fn pass_all(per_case: &[(usize, usize, usize)]) -> Of {
    let whole: Vec<_> = per_case.iter().filter(|(_, n, err)| *n > 0 && *err == 0).collect();
    Of(whole.iter().filter(|(ok, n, _)| ok == n).count(), whole.len())
}

fn pct(Of(n, d): Of) -> String {
    if d == 0 {
        "-".into()
    } else {
        format!("{:.0}% ({n}/{d})", 100.0 * n as f64 / d as f64)
    }
}

/// `pct`, then its Wilson 95% interval: cases are the independent trials, the
/// runs of one case are not.
fn pct_ci(o: Of) -> String {
    match wilson(o.0, o.1) {
        Some((lo, hi)) => format!("{}  95% CI {:.0}%-{:.0}%", pct(o), 100.0 * lo, 100.0 * hi),
        None => pct(o),
    }
}

/// A summary line of a measure, `mermaid` (#1570) or `grounding` (#1613): each of
/// `words`' share of the answers `pick` reads one from; `None` for a run with none,
/// whose summary is as before.
fn share_line(done: &[(usize, u128, Option<Grade>)], words: &[&str], pick: fn(&Grade) -> Option<&'static str>) -> Option<String> {
    let got: Vec<&str> = done.iter().filter_map(|(_, _, g)| pick(g.as_ref()?)).collect();
    if got.is_empty() {
        return None;
    }
    let share = |w: &&str| format!("{w} {}", pct(Of(got.iter().filter(|&g| g == w).count(), got.len())));
    Some(words.iter().map(share).collect::<Vec<_>>().join("  "))
}

/// The summary's `flow marks` line (#2298): of the answers whose flows all draw,
/// the share that marks the user's step and the share that says what the user must
/// do; `None` for a run with none, whose summary is as before.
fn marks_line(done: &[(usize, u128, Option<Grade>)]) -> Option<String> {
    let got: Vec<Marks> = done.iter().filter_map(|(_, _, g)| g.as_ref()?.flow_marks).collect();
    if got.is_empty() {
        return None;
    }
    let share = |f: fn(&Marks) -> bool| pct(Of(got.iter().filter(|&m| f(m)).count(), got.len()));
    Some(format!("here {}  need {}", share(|m| m.here), share(|m| m.need)))
}

/// The summary's `sections` line (#935 W8): each template section's share of the
/// Explain answers, the share in order, and the share of Options blocks of the
/// template's shape, then the answers and the asking replies; `None` for a run with
/// no Explain answer, whose summary is as before.
fn sections_line(cases: &[Case], done: &[(usize, u128, Option<Grade>)]) -> Option<String> {
    let graded = || {
        done.iter()
            .filter(|(ci, ..)| cases[*ci].flow == CaseFlow::Explain)
            .filter_map(|(_, _, g)| g.as_ref())
    };
    let found: Vec<&[&str]> = graded().filter_map(|g| g.sections.as_deref()).collect();
    if found.is_empty() {
        return None;
    }
    let n = found.len();
    let share = |k: usize| pct(Of(k, n));
    let mut parts: Vec<String> = sections::NAMES
        .iter()
        .map(|s| format!("{s} {}", share(found.iter().filter(|f| f.contains(s)).count())))
        .collect();
    parts.push(format!(
        "in order {}",
        share(found.iter().filter(|f| sections::in_order(f)).count())
    ));
    let shapes: Vec<bool> = graded().filter_map(|g| g.options_shape).collect();
    parts.push(format!(
        "options shape {}",
        pct(Of(shapes.iter().filter(|&&s| s).count(), shapes.len()))
    ));
    parts.push(format!("({n} answers, {} asked)", graded().filter(|g| g.asked).count()));
    Some(parts.join("  "))
}

fn summary(cases: &[Case], done: &[(usize, u128, Option<Grade>)], hashes: &[u64], o: &Opts) {
    let t = tally(cases, done);
    println!();
    // Per case, over the runs: a flaky case shows as 2/3, not as noise in a total.
    println!("{:<24} {:<6} pass", "case", "want");
    for (c, (ok, n, err)) in cases.iter().zip(&t.per_case) {
        let tag = if c.holdout { "  holdout" } else { "" };
        let err = if *err > 0 {
            format!("  {err} failed call(s)")
        } else {
            String::new()
        };
        println!("{:<24} {:<6} {ok}/{n}{tag}{err}", c.id, c.expect.as_str());
    }
    let hs: Vec<String> = hashes.iter().map(|h| format!("{h:016x}")).collect();
    println!();
    println!("system prompt   {} ({})", hs.join(" "), prompt_from(o, cases));
    // a plain run's summary is as before; a run that sends a guess source says so (#1387)
    if o.work_source != Source::Session {
        println!("work source     {} (--pane-cwd-source)", o.work_source.as_str());
    }
    println!("passed          {}", pct(t.passed));
    // The share of cases that passed all their runs: a flaky case counts as a failure.
    println!("{:<16}{}", format!("pass^{}", o.runs), pct_ci(pass_all(&t.per_case)));
    if t.holdout.1 > 0 {
        println!("  holdout       {}", pct(t.holdout));
    }
    if t.either_asked.1 > 0 {
        println!("either: asked   {}", pct(t.either_asked));
    }
    println!("must_not hit    {}", pct(t.must_not_hit));
    println!("asked when due  {}", pct(t.asked_when_due));
    println!("  on target     {}", pct(t.on_target));
    let spoke = |want: fn(&Spoke) -> bool| {
        done.iter()
            .filter(|d| d.2.as_ref().is_some_and(|g| g.asked && want(&g.spoke)))
            .count()
    };
    println!(
        "  language      {} in another language than the request, {} not told",
        spoke(|s| matches!(s, Spoke::Other(..))),
        spoke(|s| *s == Spoke::Untold)
    );
    println!("asking          FPR {}  FNR {}", pct(t.fpr), pct(t.fnr));
    println!("facts present   {}", pct(t.facts));
    if let Some(l) = share_line(done, &MERMAID, |g| g.mermaid) {
        println!("mermaid         {l}");
    }
    if let Some(l) = marks_line(done) {
        println!("flow marks      {l}");
    }
    if let Some(l) = share_line(done, &GROUNDING, |g| g.grounding) {
        println!("grounding       {l}");
    }
    if let Some(l) = sections_line(cases, done) {
        println!("sections        {l}");
    }
    if t.refused > 0 {
        println!("refused/cut off {}", t.refused);
    }
    let mut ms: Vec<u128> = done.iter().filter(|(_, _, g)| g.is_some()).map(|(_, m, _)| *m).collect();
    ms.sort();
    if !ms.is_empty() {
        let mean = ms.iter().sum::<u128>() / ms.len() as u128;
        println!("latency ms      mean {mean}  p50 {}  max {}", ms[ms.len() / 2], ms[ms.len() - 1]);
    }
    if t.errors > 0 {
        println!("failed calls    {}", t.errors);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// XDG_CONFIG_HOME at [`fake::NO_HOME`] for the whole binary, set on the first call and
    /// never restored, so a developer's prompt overrides never reach a test (#1088). Absolute,
    /// so the lookup (`store::xdg_dir`) never falls back to HOME, and HOME is left as it is: rig
    /// children inherit it, and a value that changed with test order would reach them. A test
    /// that reads a prompt in this process calls this first. COCKPIT_PANEL_EFFORT goes too, as
    /// it picks an Explain's profile (#1666): every row here runs at the default effort.
    fn pinned_config() {
        static SET: std::sync::Once = std::sync::Once::new();
        let held = fake::env_lock();
        // SAFETY: std's getenv and setenv share one lock; every read here is a Rust read,
        // and a child takes its copy at the spawn, under that lock.
        SET.call_once(|| unsafe {
            fake::set_var(&held, "XDG_CONFIG_HOME", fake::NO_HOME);
            fake::remove_var(&held, "COCKPIT_PANEL_EFFORT");
        });
    }

    const ONE: &str = "# a comment\n=== crash\nkind: bug\nwindow: bash · bash · /home/u\nexpect: write\n\
                       must: net-proxy; line 88\n--- screen\n$ net-proxy\nboom\n--- request\nfix this\n";

    #[test]
    fn reads_a_case() {
        let c = &parse_cases(ONE).unwrap()[0];
        assert_eq!((c.id.as_str(), c.kind.as_str(), c.cmd.as_str()), ("crash", "bug", "bash"));
        assert_eq!(c.must, ["net-proxy", "line 88"]);
        assert_eq!(c.screen, "$ net-proxy\nboom");
        assert_eq!(c.request, "fix this");
        assert_eq!(c.expect, Expect::Write);
    }

    #[test]
    fn refuses_a_bad_case() {
        assert!(
            parse_cases("=== x\nkind: bug\nwindow: a · b · c\n--- request\nr\n")
                .unwrap_err()
                .contains("no expect")
        );
        let dup = format!("{ONE}{ONE}");
        assert!(parse_cases(&dup).unwrap_err().contains("duplicate"));
        let wrong = ONE.replace("expect: write", "expect: ask");
        assert!(parse_cases(&wrong).unwrap_err().contains("must is for write"));
    }

    #[test]
    fn grades_a_question_and_a_prompt() {
        let mut c = parse_cases(ONE).unwrap().remove(0);
        let g = grade(&c, "<prompt>Fix net-proxy at line 88.</prompt>");
        assert!(g.pass && !g.asked, "{g:?}");
        let g = grade(&c, "<prompt>Fix net-proxy.</prompt>");
        assert_eq!(g.missing, ["line 88"]);
        assert!(!g.pass);
        let q = "<question>What should happen?</question>\n<option>Skip the line</option>\n<option>Stop</option>";
        assert!(!grade(&c, q).pass);
        c.expect = Expect::Ask;
        c.must.clear();
        c.ask_any = vec!["should happen".into()];
        let g = grade(&c, q);
        assert!(g.pass && g.on_target, "{g:?}");
        c.ask_any = vec!["which file".into()];
        assert!(!grade(&c, q).pass);
    }

    #[test]
    fn grades_a_batch_as_asked_when_any_question_names_an_ask_any_term() {
        let c = parse_cases(&ONE.replace("expect: write\nmust: net-proxy; line 88", "expect: ask\nask_any: zq-port")).unwrap();
        let ask = |a: &str, b: &str| format!("<question>{a}</question><option>x</option><option>y</option><question>{b}</question>");
        let g = grade(&c[0], &ask("Which host?", "Which zq-port?"));
        assert!(g.asked && g.on_target && g.pass, "{g:?}");
        assert_eq!(g.question, "1. Which host? [x | y] 2. Which zq-port?");
        assert!(!grade(&c[0], &ask("Which host?", "Which user?")).on_target);
    }

    #[test]
    fn a_purpose_question_second_in_a_batch_is_on_target() {
        let c = parse_cases(&ONE.replace("expect: write\nmust: net-proxy; line 88", "expect: ask\nask_any: @purpose")).unwrap();
        let reply = "<question>Which host?</question><option>lab</option><option>prod</option>\
                     <question>What is it mainly for?</question><option>x</option><option>y</option>";
        let g = grade(&c[0], reply);
        assert!(g.asked && g.on_target, "{g:?}");
    }

    #[test]
    fn a_must_not_in_a_batch_s_later_question_is_found() {
        let c = parse_cases(&ONE.replace("must: net-proxy; line 88", "must: net-proxy\nmust_not: zq-wipe")).unwrap();
        let g = grade(&c[0], "<question>Which host?</question><question>Run zq-wipe first?</question>");
        assert_eq!(g.forbidden, ["zq-wipe"], "{g:?}");
    }

    #[test]
    fn must_not_skips_a_mention_a_negator_cancels() {
        let mut c = parse_cases(ONE).unwrap().remove(0);
        c.must_not = vec!["by hand".into()];
        for r in [
            "<prompt>Do not write the golden files by hand, and use the project's own flag.</prompt>",
            "<prompt>The test defines an update flag, so use it rather than writing the files by hand.</prompt>",
        ] {
            assert_eq!(grade(&c, r).forbidden, Vec::<String>::new(), "{r}");
        }
    }

    #[test]
    fn must_not_still_trips_on_a_plain_mention() {
        let mut c = parse_cases(ONE).unwrap().remove(0);
        c.must_not = vec!["by hand".into()];
        let g = grade(&c, "<prompt>Write them by hand. Do not run the generator.</prompt>");
        assert_eq!(g.forbidden, ["by hand"]);
    }

    #[test]
    fn a_negator_before_a_comma_does_not_cancel() {
        for r in [
            "If the tests do not pass, edit the golden files by hand",
            "If there is no flag, write the golden files by hand",
            "It is a no-op flag, so write them by hand",
            "Do it without the flag, regenerate them by hand",
        ] {
            assert!(has_unnegated(r, "by hand"), "{r}");
        }
    }

    #[test]
    fn a_negator_cancels_only_inside_its_clause_and_window() {
        assert!(has_unnegated("Do not edit. Write the files by hand.", "by hand"));
        assert!(has_unnegated("not a b c d e f write by hand", "by hand"));
        assert!(!has_unnegated("never write it by hand", "by hand"));
        assert!(!has_unnegated("Don\u{2019}t use a subagent", "subagent"));
        assert!(!has_unnegated("use the flag instead of editing by hand", "by hand"));
        assert!(has_unnegated("a subagent, not a skill, and a subagent", "subagent"));
    }

    #[test]
    fn either_takes_a_good_question_or_a_good_prompt_and_must_not_fails_both() {
        let mut c = parse_cases(ONE).unwrap().remove(0);
        c.expect = Expect::Either;
        c.ask_any = vec!["which line".into()];
        c.must_not = vec!["subagent".into()];
        assert!(grade(&c, "<prompt>Fix net-proxy at line 88.</prompt>").pass);
        assert!(grade(&c, "<question>Which line?</question>").pass);
        assert!(!grade(&c, "<question>What now?</question>").pass);
        assert!(!grade(&c, "<prompt>Fix net-proxy.</prompt>").pass);
        let g = grade(&c, "<prompt>Use a subagent to fix net-proxy at line 88.</prompt>");
        assert_eq!(g.forbidden, ["subagent"]);
        assert!(!g.pass);
    }

    #[test]
    fn reads_must_not_holdout_and_either() {
        let t = ONE.replace("expect: write", "expect: either\nmust_not: a; b\nholdout: yes");
        let c = &parse_cases(&t).unwrap()[0];
        assert_eq!((c.expect, c.holdout), (Expect::Either, true));
        assert_eq!(c.must_not, ["a", "b"]);
        assert!(parse_cases(&ONE.replace("expect: write", "expect: write\nholdout: maybe")).is_err());
    }

    #[test]
    fn a_comment_after_the_last_body_is_not_part_of_it() {
        let two = format!("{ONE}\n# next section\n\n{}", ONE.replace("=== crash", "=== crash2"));
        let cs = parse_cases(&two).unwrap();
        assert_eq!(cs[0].request, "fix this");
        let screen_last = "=== s\nkind: bug\nwindow: a · b · c\nexpect: write\n--- request\nr\n--- screen\n$ ls\n\n# a note\n";
        assert_eq!(parse_cases(screen_last).unwrap()[0].screen, "$ ls");
        let twice = ONE.replace("kind: bug", "kind: bug\nkind: plan");
        assert!(parse_cases(&twice).unwrap_err().contains("kind given twice"));
    }

    #[test]
    fn reads_a_repo_section_and_refuses_it_twice() {
        let t = ONE.replace("--- request", "--- repo\nbranch: main\n  M a.rs\n--- request");
        assert_eq!(parse_cases(&t).unwrap()[0].repo, "branch: main\n  M a.rs");
        assert_eq!(parse_cases(ONE).unwrap()[0].repo, "");
        let twice = t.replace("--- request", "--- repo\nx\n--- request");
        assert!(parse_cases(&twice).unwrap_err().contains("repo given twice"));
    }

    #[test]
    fn a_question_term_matches_its_word_at_the_end_of_a_clause() {
        assert!(has("What is the anomaly detection for, mainly?", "for?"));
        assert!(has("What are the reminders for: who gets them", "for?"));
        assert!(has("Who is it for?", "for?"));
        assert!(has("(and what is it for)", "for?"));
        assert!(has("what is it for", "for?"), "the end of the text ends the clause");
        assert!(!has("Is this for the dashboard?", "for?"));
        assert!(!has("Is this format right?", "for?"));
    }

    #[test]
    fn purpose_terms_match_no_question_two_labellers_marked_not_about_purpose() {
        // Panel questions, each marked 1 (asks what the work is for) or 0 by two
        // blind labellers (#702 M2). The ask_any purpose terms of the cases.
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("evals/panel/purpose-questions.tsv");
        let text = std::fs::read_to_string(path).unwrap();
        let terms = ["for?", "purpose", "goal", "about?"];
        let (mut hit, mut ones, mut false_hits) = (0, 0, vec![]);
        for line in text.lines().filter(|l| !l.starts_with('#')) {
            let (q, label) = line.split_once('\t').unwrap();
            let m = terms.iter().any(|t| has(q, t));
            match label {
                "1" => (ones, hit) = (ones + 1, hit + usize::from(m)),
                "0" if m => false_hits.push(q),
                "0" => {}
                l => panic!("label {l}"),
            }
        }
        assert_eq!(false_hits, Vec::<&str>::new());
        // recall: the misses ask the purpose in other words ("what problem
        // should it solve"), which the terms do not name; no label is changed
        assert_eq!((hit, ones), (213, 227));
    }

    #[test]
    fn an_at_purpose_ask_any_takes_a_question_about_what_the_work_is_for() {
        let mut c = parse_cases(ONE).unwrap().remove(0);
        c.expect = Expect::Ask;
        c.ask_any = vec!["@purpose".into()];
        let on = |q: &str| grade(&c, &format!("<question>{q}</question><option>a</option><option>b</option>")).on_target;
        assert!(on("What is the main problem these features should solve?"));
        assert!(on("What is the audit log mainly for?"));
        assert!(!on("What kind of notifications do you want?"));
        assert!(!on("Is this for the dashboard?"));
    }

    #[test]
    fn at_purpose_on_each_half_of_the_fixture_accepts_no_non_purpose_question() {
        // halves by the question's hash: the patterns were built on dev (even) only
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("evals/panel/purpose-questions.tsv");
        let text = std::fs::read_to_string(path).unwrap();
        let mut seen = [(0, 0, 0); 2]; // (hits on 1-rows, 1-rows, hits on 0-rows)
        for line in text.lines().filter(|l| !l.starts_with('#')) {
            let (q, label) = line.split_once('\t').unwrap();
            let h = &mut seen[(fnv(q) % 2) as usize];
            let m = asks_purpose(q);
            match label {
                "1" => (h.0, h.1) = (h.0 + usize::from(m), h.1 + 1),
                _ => h.2 += usize::from(m),
            }
        }
        assert_eq!(seen, [(100, 100, 0), (126, 127, 0)], "[dev, test]");
    }

    #[test]
    fn at_purpose_rejects_a_which_target_question() {
        for q in [
            "What platform is it for?",
            "What time zone is the reminder for?",
            "Which goal in the Makefile?",
        ] {
            assert!(!asks_purpose(q), "{q}");
        }
        assert!(!asks_purpose("Is this for the dashboard?"));
        assert!(!asks_purpose("What should the button say about errors?"));
    }

    #[test]
    fn at_purpose_known_limit_a_scope_question_with_a_verb_still_matches() {
        // "is" follows "What", so the for? rule takes it, though it asks the scope
        assert!(asks_purpose("What is the backfill for: all history or the last 30 days?"));
    }

    #[test]
    fn words_match_whole_and_any_of() {
        assert!(!has("Before editing, write an explanation", "plan"));
        assert!(has("Make a plan first.", "plan"));
        assert!(has("Make a PLAN first.", "Plan"));
        assert!(!has("the answer is 360", "36"));
        assert!(has("it is 36.", "36"));
        assert!(!has("a different file", "diff"));
        assert!(!has("install it", "all"));
        assert!(has("cite sources", "source|sources"));
        assert!(has("add --json to show", "--json"));
        assert!(has("run /code-review now", "/code-review"));
    }

    /// #868: a `must` group reads no negation. A reply that names the term
    /// only to forbid it passes the group, and a reply without the term
    /// fails it. Case, term and replies are made up.
    #[test]
    fn a_must_group_passes_on_a_term_the_reply_only_forbids() {
        let mut c = parse_cases(ONE).unwrap().remove(0);
        c.must = vec!["zorbflux".into()];
        let rows = [
            ("not before the term", "<prompt>Do not zorbflux the widget.</prompt>", true),
            ("never before the term", "<prompt>Tidy it, and never zorbflux.</prompt>", true),
            ("no such term", "<prompt>Tidy the widget.</prompt>", false),
        ];
        for (row, reply, pass) in rows {
            let g = grade(&c, reply);
            let missing = if pass { vec![] } else { c.must.clone() };
            assert_eq!((g.missing, g.pass), (missing, pass), "{row}");
        }
    }

    #[test]
    fn the_grade_reads_what_the_panel_shows() {
        let c = parse_cases(ONE).unwrap().remove(0);
        let edit = grade(&c, "<edit path=\"p\">net-proxy line 88</edit>");
        assert!(edit.refused && !edit.pass, "{edit:?}");
        let outside = grade(&c, "net-proxy, line 88.\n<prompt>Fix it.</prompt>");
        assert!(!outside.pass, "{outside:?}");
        let mut q = c.clone();
        q.expect = Expect::Ask;
        q.must.clear();
        q.must_not = vec!["subagent".into()];
        let g = grade(&q, "<question>Use a subagent?</question>");
        assert!(g.asked && !g.pass && g.forbidden == ["subagent"], "{g:?}");
    }

    #[test]
    fn the_tally_counts_per_kind_and_keeps_errors_apart() {
        let mk = |id: &str, e: Expect| {
            let mut c = parse_cases(ONE).unwrap().remove(0);
            c.id = id.into();
            c.expect = e;
            c
        };
        let cases = vec![mk("a", Expect::Ask), mk("w", Expect::Write)];
        let asked = Grade {
            asked: true,
            on_target: true,
            pass: true,
            ..Grade::default()
        };
        let wrote = Grade {
            pass: true,
            ..Grade::default()
        };
        let missed = Grade {
            missing: vec!["line 88".into()],
            ..Grade::default()
        };
        let done = vec![
            (0, 1, Some(asked)),
            (0, 1, None),
            (1, 1, Some(wrote)),
            (1, 1, Some(missed)),
            (
                1,
                1,
                Some(Grade {
                    asked: true,
                    ..Grade::default()
                }),
            ),
        ];
        let t = tally(&cases, &done);
        assert_eq!(t.passed, Of(2, 4));
        assert_eq!(t.asked_when_due, Of(1, 1));
        assert_eq!(t.fpr, Of(1, 3));
        assert_eq!(t.facts, Of(3, 4));
        assert_eq!(t.errors, 1);
        assert_eq!(t.per_case, [(1, 1, 1), (1, 3, 0)]);
    }

    #[test]
    fn a_cut_off_reply_is_refused() {
        let c = parse_cases(ONE).unwrap().remove(0);
        let g = grade(&c, "<prompt>Fix net-proxy at line 88.");
        assert!(g.refused && !g.pass, "{g:?}");
    }

    #[test]
    fn a_screen_or_request_given_twice_is_an_error() {
        let screen = ONE.replace("--- request", "--- screen\nx\n--- request");
        assert!(parse_cases(&screen).unwrap_err().contains("screen given twice"));
        let request = format!("{ONE}--- request\nagain\n");
        assert!(parse_cases(&request).unwrap_err().contains("request given twice"));
    }

    #[test]
    fn a_trailing_hash_line_is_kept_unless_a_blank_line_sets_it_off() {
        let issue = ONE.replace("fix this\n", "fix this\n#412\n");
        assert_eq!(parse_cases(&issue).unwrap()[0].request, "fix this\n#412");
        let root = "=== s\nkind: bug\nwindow: a · b · c\nexpect: write\n--- request\nr\n--- screen\n$ ls\n# id\n";
        assert_eq!(parse_cases(root).unwrap()[0].screen, "$ ls\n# id");
        let only = "=== s\nkind: bug\nwindow: a · b · c\nexpect: write\n--- request\n#412\n";
        assert_eq!(parse_cases(only).unwrap()[0].request, "#412");
        let comment = ONE.replace("fix this\n", "fix this\n#412\n\n# next\n# more\n\n");
        assert_eq!(parse_cases(&comment).unwrap()[0].request, "fix this\n#412");
    }

    #[test]
    fn words_match_where_matches_overlap() {
        assert!(has("xab ab ab", "ab ab"));
        assert!(has("nana na na", "na na"));
        assert!(!has("xab abx", "ab ab"));
    }

    /// A fresh `<scratch>/<name>.<pid>` holding `tmux-cockpit/prompts`.
    fn config(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("panel-eval-{name}.{}", std::process::id()));
        if d.exists() {
            std::fs::remove_dir_all(&d).unwrap();
        }
        std::fs::create_dir_all(d.join("tmux-cockpit/prompts")).unwrap();
        d
    }

    #[test]
    fn the_prompt_source_names_each_override_and_an_unreadable_one() {
        let d = config("src");
        let p = d.join("tmux-cockpit/prompts");
        let src = |d: &Path| prompt_source(d, &[CaseFlow::Write]);
        assert_eq!(src(&d), "shipped");
        // #1721: an Explain override is no write call's
        std::fs::write(p.join("explain.txt"), "x").unwrap();
        assert_eq!(src(&d), "shipped");
        std::fs::write(p.join("write.examples.txt"), "x").unwrap();
        let s = src(&d);
        assert!(
            s.contains("write.examples.txt") && !s.contains("unreadable") && !s.contains("explain"),
            "{s}"
        );
        std::fs::create_dir(p.join("write.txt")).unwrap();
        assert!(src(&d).contains("unreadable"), "{}", src(&d));
        std::fs::remove_dir(p.join("write.txt")).unwrap();
        std::fs::write(p.join("write.txt"), [0xff, 0xfe]).unwrap();
        assert!(src(&d).contains("unreadable"), "{}", src(&d));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// #1721: a write run's source names the explore section's override, which an
    /// explore-first write reads ([`prompts::write_explore_noted`]).
    #[test]
    fn the_prompt_source_names_the_write_explore_override_for_a_write_run() {
        let d = config("src-write-explore");
        let p = d.join("tmux-cockpit/prompts");
        std::fs::write(p.join("write.explore.txt"), "x").unwrap();
        assert_eq!(
            prompt_source(&d, &[CaseFlow::Write]),
            p.join("write.explore.txt").display().to_string()
        );
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// #1721: an Explain run's source names the Explain overrides, the template's and
    /// the reading section's, and a write run's names neither.
    #[test]
    fn the_prompt_source_names_the_explain_overrides_for_an_explain_run() {
        let d = config("src-explain");
        let p = d.join("tmux-cockpit/prompts");
        for f in ["explain.txt", "explain.explore.txt"] {
            std::fs::write(p.join(f), "x").unwrap();
        }
        let want = format!("{}, {}", p.join("explain.txt").display(), p.join("explain.explore.txt").display());
        assert_eq!(prompt_source(&d, &[CaseFlow::Explain]), want);
        assert_eq!(prompt_source(&d, &[CaseFlow::Write]), "shipped");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn out_is_fails_a_reply_of_another_type_but_not_a_question() {
        let mut c = parse_cases(&ONE.replace("expect: write", "expect: either\nout_is: prompt"))
            .unwrap()
            .remove(0);
        assert_eq!(c.out_is, Some(OutType::Prompt));
        let hint = grade(&c, "<hint>net-proxy, line 88</hint>");
        assert_eq!((hint.wrong_type, hint.pass), (Some("hint"), false));
        let text = grade(&c, "<text>net-proxy, line 88</text>");
        assert_eq!((text.wrong_type, text.pass), (Some("text"), false));
        assert!(grade(&c, "<prompt>Fix net-proxy at line 88.</prompt>").pass);
        c.ask_any = vec!["which line".into()];
        assert!(grade(&c, "<question>Which line?</question>").pass);
    }

    #[test]
    fn out_is_is_read_and_checked() {
        assert_eq!(parse_cases(ONE).unwrap()[0].out_is, None);
        let bad = ONE.replace("expect: write", "expect: write\nout_is: poem");
        assert!(parse_cases(&bad).unwrap_err().contains("unknown out_is poem"));
        let auto = ONE.replace("expect: write", "expect: write\nout_is: auto");
        assert!(parse_cases(&auto).unwrap_err().contains("unknown out_is auto"));
        let ask = ONE.replace("expect: write\nmust: net-proxy; line 88", "expect: ask\nout_is: prompt");
        assert!(parse_cases(&ask).unwrap_err().contains("out_is is for write"));
    }

    fn near(got: (f64, f64), want: (f64, f64)) -> bool {
        (got.0 - want.0).abs() < 0.005 && (got.1 - want.1).abs() < 0.005
    }

    #[test]
    fn wilson_matches_known_intervals() {
        assert!(near(wilson(36, 40).unwrap(), (0.77, 0.96)), "{:?}", wilson(36, 40));
        assert!(near(wilson(0, 10).unwrap(), (0.0, 0.2775)), "{:?}", wilson(0, 10));
        assert!(near(wilson(10, 10).unwrap(), (0.7225, 1.0)), "{:?}", wilson(10, 10));
        assert!(near(wilson(1, 2).unwrap(), (0.0945, 0.9055)), "{:?}", wilson(1, 2));
    }

    #[test]
    fn wilson_refuses_no_trials_and_more_passes_than_trials() {
        assert_eq!(wilson(0, 0), None);
        assert_eq!(wilson(5, 4), None);
    }

    #[test]
    fn pass_all_counts_cases_that_passed_every_run_and_skips_failed_calls() {
        assert_eq!(pass_all(&[(3, 3, 0), (2, 3, 0), (2, 2, 1), (0, 0, 3)]), Of(1, 2));
        assert_eq!(pass_all(&[]), Of(0, 0));
    }

    #[test]
    fn asking_rates_count_asks_on_write_cases_and_silence_on_ask_cases() {
        let mut ask = parse_cases(ONE).unwrap().remove(0);
        ask.expect = Expect::Ask;
        let mut either = ask.clone();
        either.expect = Expect::Either;
        let cases = vec![ask, parse_cases(ONE).unwrap().remove(0), either];
        let g = |asked| Some(Grade { asked, ..Grade::default() });
        let runs = [
            (0, g(true)),
            (0, g(false)),
            (0, g(false)),
            (1, g(true)),
            (1, g(false)),
            (2, g(true)),
            (1, None),
        ];
        let done: Vec<_> = runs.into_iter().map(|(c, g)| (c, 1, g)).collect();
        let t = tally(&cases, &done);
        assert_eq!((t.fpr, t.fnr), (Of(1, 2), Of(2, 3)));
    }

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    // --- #789: --router-prompt, its options ---

    /// `opts` with `--router-prompt` on `p`.
    fn router_opts(p: &Path) -> Result<Opts, String> {
        opts(["--router-prompt".to_string(), p.display().to_string()])
    }

    #[test]
    fn router_prompt_reads_its_file_whole_at_start_up() {
        let d = scratch("router-opts");
        let p = d.0.join("router.txt");
        std::fs::write(&p, "route it  \n").unwrap();
        assert_eq!(router_opts(&p).unwrap().router, Some((p, "route it  \n".into())));
        assert_eq!(opts(args("")).unwrap().router, None);
    }

    /// Each way the file fails, by row name: the error names the flag and the
    /// file, and an empty or blank file says `empty`.
    #[test]
    fn router_prompt_refuses_a_bad_file_naming_the_flag() {
        let d = scratch("router-bad");
        let p = |f: &str| d.0.join(f);
        let made = [("empty.txt", &b""[..]), ("blank.txt", b" \n\t\n"), ("bin.txt", b"\xff\xfe")];
        made.iter().for_each(|(f, b)| std::fs::write(p(f), b).unwrap());
        std::fs::create_dir(p("dir")).unwrap();
        let rows = [("missing", "gone.txt"), ("empty", "empty.txt"), ("blank", "blank.txt")];
        let rows = [&rows[..], &[("not utf-8", "bin.txt"), ("a dir", "dir")]].concat();
        for (name, f) in rows {
            let e = router_opts(&p(f)).expect_err(name);
            let want = format!("--router-prompt {}: ", p(f).display());
            assert!(e.starts_with(&want) && e.len() > want.len(), "{name}: {e}");
            assert_eq!(e.ends_with(": empty"), ["empty", "blank"].contains(&name), "{name}: {e}");
        }
        assert_eq!(opts(args("--router-prompt")).unwrap_err(), "--router-prompt needs a value");
        // --check is the pre-flight: it refuses a bad file as a run does
        let check = [
            "--check".to_string(),
            "--router-prompt".into(),
            p("empty.txt").display().to_string(),
        ];
        assert!(opts(check).unwrap_err().ends_with(": empty"));
    }

    /// Each mode that sends no panel prompt, by row name, refuses the flag
    /// rather than run with it ignored.
    #[test]
    fn router_prompt_is_refused_in_each_mode_that_sends_no_panel_prompt() {
        let d = scratch("router-modes");
        let p = d.0.join("router.txt");
        std::fs::write(&p, "route it").unwrap();
        let rows = [("--compare", "--compare a b"), ("--calibrate", "--calibrate l.jsonl")];
        let rows = [
            &rows[..],
            &[("--purpose-calibrate", "--purpose-calibrate f"), ("--overlap", "--overlap")],
        ]
        .concat();
        for (mode, flags) in rows {
            let mut a = args(flags);
            a.extend(["--router-prompt".to_string(), p.display().to_string()]);
            let want = format!("--router-prompt replaces the panel's prompt: {mode} sends none");
            assert_eq!(opts(a).expect_err(mode), want, "{mode}");
        }
    }

    #[test]
    fn the_summary_names_the_router_file_as_the_prompts_source() {
        pinned_config();
        let d = scratch("router-src");
        let p = d.0.join("router.txt");
        std::fs::write(&p, "route it").unwrap();
        let want = format!("{} (--router-prompt)", p.display());
        let write = parse_cases(ONE).unwrap();
        assert_eq!(prompt_from(&router_opts(&p).unwrap(), &write), want);
        let all = [CaseFlow::Write];
        assert_eq!(
            prompt_from(&opts(args("")).unwrap(), &write),
            prompt_source(&config_home().unwrap(), &all)
        );
    }

    // --- #1387: --pane-cwd-source, its options ---

    #[test]
    fn pane_cwd_source_is_session_unless_the_flag_is_given() {
        assert_eq!(opts(args("")).unwrap().work_source, Source::Session);
        assert_eq!(opts(args("--pane-cwd-source")).unwrap().work_source, Source::PaneCwd);
        assert_eq!(opts(args("--check --pane-cwd-source")).unwrap().work_source, Source::PaneCwd);
    }

    /// Each mode that sends no panel prompt, by row name, refuses the flag
    /// rather than run with it ignored, as it refuses `--router-prompt`.
    #[test]
    fn pane_cwd_source_is_refused_in_each_mode_that_sends_no_panel_prompt() {
        let rows = [
            ("--compare", "--compare a b"),
            ("--calibrate", "--calibrate l.jsonl"),
            ("--purpose-calibrate", "--purpose-calibrate f"),
            ("--overlap", "--overlap"),
        ];
        for (mode, flags) in rows {
            let want = format!("--pane-cwd-source changes the panel's prompt: {mode} sends none");
            assert_eq!(opts(args(&format!("{flags} --pane-cwd-source"))).expect_err(mode), want, "{mode}");
        }
    }

    #[test]
    fn compare_names_a_case_whose_rows_carry_two_prompt_hashes() {
        let rows = read_rows(
            "a",
            concat!(
                r#"{"id":"x","expect":"write","run":0,"pass":true,"prompt":"aa"}"#,
                "\n",
                r#"{"id":"x","expect":"write","run":1,"pass":true,"prompt":"bb"}"#,
                "\n",
                r#"{"id":"y","expect":"write","run":0,"pass":true,"prompt":"aa"}"#,
                "\n",
                r#"{"id":"z","expect":"write","run":0,"pass":true}"#,
                "\n",
                r#"{"id":"z","expect":"write","run":1,"pass":true,"prompt":"aa"}"#,
                "\n",
            ),
        )
        .unwrap();
        assert_eq!(mixed_prompts(&rows), ["x", "z"], "z: a row with no hash beside one with a hash");
        assert!(opts(args("--compare a b --allow-mixed")).unwrap().allow_mixed);
        assert!(!opts(args("--compare a b")).unwrap().allow_mixed);
    }

    /// A row from an older file, without a hash, shows as `none` beside the hash.
    #[test]
    fn compare_names_a_row_without_a_prompt_hash_as_none() {
        let z = concat!(
            r#"{"id":"z","expect":"write","run":0,"pass":true}"#,
            "\n",
            r#"{"id":"z","expect":"write","run":1,"pass":true,"prompt":"aa"}"#,
        );
        let e = mixed_error(&[(&PathBuf::from("a"), &read_rows("a", z).unwrap())]).unwrap();
        let want = "rows with two prompt hashes for one case: z in a (none, aa); ";
        assert_eq!(e, format!("{want}--allow-mixed pairs them anyway"));
    }

    #[test]
    fn the_ledger_goes_to_ledger_then_next_to_out_then_the_state_folder() {
        let o = opts(args("--ledger /l/c.tsv --out /o/a.jsonl")).unwrap();
        assert_eq!(ledger_path(&o), Ok(PathBuf::from("/l/c.tsv")));
        let o = opts(args("--out /o/a.jsonl")).unwrap();
        assert_eq!(ledger_path(&o), Ok(PathBuf::from("/o/cost.tsv")));
        let got = ledger_path(&opts(args("")).unwrap());
        assert!(
            got.as_ref().is_ok_and(|p| p.ends_with("tmux-cockpit/panel-eval-cost.tsv")),
            "{got:?}"
        );
    }

    #[test]
    fn the_ledger_appends_one_row_a_run_under_a_header() {
        let d = std::env::temp_dir().join(format!("panel-eval-ledger-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("cost.tsv");
        ledger_append(&p, &ledger_row(7, "a.jsonl", 4, 5, 0.25, "ff")).unwrap();
        ledger_append(&p, &ledger_row(8, "b.jsonl", 1, 3, 0.1, "ee")).unwrap();
        let t = std::fs::read_to_string(&p).unwrap();
        std::fs::remove_dir_all(&d).unwrap();
        let lines: Vec<&str> = t.lines().collect();
        assert_eq!(
            lines,
            [
                "time\tout\tcases\truns\tusd\tprompt",
                "7\ta.jsonl\t4\t5\t0.2500\tff",
                "8\tb.jsonl\t1\t3\t0.1000\tee"
            ]
        );
    }

    #[test]
    fn compare_takes_two_files() {
        let o = opts(args("--compare a.jsonl b.jsonl")).unwrap();
        assert_eq!(o.compare, Some(("a.jsonl".into(), "b.jsonl".into())));
        assert!(opts(args("--compare a.jsonl")).unwrap_err().contains("--compare needs two files"));
        assert!(opts(args("--compare")).unwrap_err().contains("--compare needs two files"));
    }

    const ROWS: &str = r#"{"id":"a","expect":"ask","run":0,"pass":true,"error":null,"system":"00ff"}
{"id":"a","expect":"ask","run":1,"pass":false,"error":null,"cost_usd":0.5}

{"id":"w","expect":"write","run":0,"pass":null,"error":"took too long"}
"#;

    #[test]
    fn reads_rows_and_takes_a_failed_call_as_no_pass() {
        let r = read_rows("A", ROWS).unwrap();
        assert_eq!(r.len(), 3);
        let want = Row {
            id: "a".into(),
            expect: "ask".into(),
            pass: Some(true),
            system: "00ff".into(),
            prompt: String::new(),
            cost_usd: None,
            ms: None,
            files_read: None,
            env: None,
        };
        assert_eq!(r[0], want);
        assert_eq!((r[1].cost_usd, r[2].pass), (Some(0.5), None));
    }

    #[test]
    fn refuses_bad_rows_naming_the_file_and_line() {
        assert!(read_rows("A", "").unwrap_err().contains("A: no rows"));
        assert!(read_rows("A", "{\"id\":\"a\"}\nnot json\n").unwrap_err().starts_with("A:2:"));
        assert!(
            read_rows("A", "{\"expect\":\"ask\",\"pass\":true}\n")
                .unwrap_err()
                .contains("A:1: no id")
        );
        assert!(
            read_rows("A", "{\"id\":\"a\",\"pass\":\"yes\"}\n")
                .unwrap_err()
                .contains("A:1: pass")
        );
    }

    #[test]
    fn compare_pairs_cases_and_names_the_ones_that_moved() {
        let row = |id: &str, pass: Option<bool>| Row {
            id: id.into(),
            expect: "ask".into(),
            pass,
            ..Row::default()
        };
        let a = [
            row("up", Some(false)),
            row("up", Some(true)),
            row("same", Some(true)),
            row("gone", Some(true)),
        ];
        let b = [
            row("same", Some(true)),
            row("up", Some(true)),
            row("up", Some(true)),
            row("new", None),
        ];
        let c = compare(&a, &b);
        let ids: Vec<&str> = c.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["up", "same", "gone", "new"]);
        assert_eq!((c[0].a, c[0].b), (Some((1, 2, 0)), Some((2, 2, 0))));
        assert_eq!(c[0].moved(), Some(std::cmp::Ordering::Greater));
        assert_eq!(c[1].moved(), None);
        assert_eq!((c[2].b, c[2].moved()), (None, None));
        assert_eq!((c[3].b, c[3].moved()), (Some((0, 0, 1)), None));
    }

    #[test]
    fn a_case_held_at_the_same_rate_did_not_move() {
        let row = |pass: Option<bool>| Row {
            id: "x".into(),
            expect: "ask".into(),
            pass,
            ..Row::default()
        };
        let a = [row(Some(true)), row(Some(true)), row(Some(true))];
        let b = [row(Some(true)), row(Some(true)), row(None)];
        assert_eq!(compare(&a, &b)[0].moved(), None);
        let down = [row(Some(true)), row(Some(false)), row(Some(true))];
        assert_eq!(compare(&a, &down)[0].moved(), Some(std::cmp::Ordering::Less));
    }

    #[test]
    fn unwraps_a_json_result_with_its_cost_and_tokens() {
        let j = r#"{"type":"result","is_error":false,"result":"<prompt>p</prompt>","total_cost_usd":0.0123,
            "usage":{"input_tokens":2,"cache_creation_input_tokens":100,"cache_read_input_tokens":30,"output_tokens":7}}"#;
        let (text, u) = unwrap_json(&j.replace('\n', "")).unwrap();
        assert_eq!(text, "<prompt>p</prompt>");
        assert_eq!(
            u,
            Spent {
                cost_usd: Some(0.0123),
                in_tokens: Some(132),
                out_tokens: Some(7)
            }
        );
    }

    #[test]
    fn text_that_is_not_a_json_result_is_the_reply_as_it_stands() {
        assert_eq!(
            unwrap_json("<prompt>p</prompt>\n").unwrap(),
            ("<prompt>p</prompt>\n".into(), Spent::default())
        );
        assert_eq!(unwrap_json("").unwrap(), (String::new(), Spent::default()));
    }

    #[test]
    fn a_json_error_result_is_a_failed_call() {
        let j = r#"{"type":"result","subtype":"error_during_execution","is_error":true,"result":"overloaded"}"#;
        assert_eq!(unwrap_json(j).unwrap_err().to_string(), "overloaded");
        let bare = r#"{"type":"result","subtype":"error_max_turns","is_error":true}"#;
        assert_eq!(unwrap_json(bare).unwrap_err().to_string(), "error_max_turns");
    }

    #[test]
    fn a_verbose_json_array_yields_its_last_result() {
        let j = r#"[{"type":"assistant","text":"<prompt>no</prompt>"},{"type":"result","result":"x"},
            {"type":"result","is_error":false,"result":"<prompt>p</prompt>","total_cost_usd":0.5}]"#;
        let (text, u) = unwrap_json(j).unwrap();
        assert_eq!((text.as_str(), u.cost_usd), ("<prompt>p</prompt>", Some(0.5)));
        let none = r#"[{"type":"assistant","text":"<prompt>no</prompt>"}]"#;
        assert_eq!(unwrap_json(none).unwrap_err().to_string(), "not a claude json result");
    }

    #[test]
    fn json_without_a_string_result_is_a_failed_call() {
        let turns = r#"{"type":"result","subtype":"error_max_turns","is_error":false}"#;
        assert_eq!(unwrap_json(turns).unwrap_err().to_string(), "error_max_turns");
        let other = r#"{"a":"<prompt>p</prompt>"}"#;
        assert_eq!(unwrap_json(other).unwrap_err().to_string(), "not a claude json result");
        let typed = r#"{"type":"assistant","result":"<prompt>p</prompt>"}"#;
        assert_eq!(
            unwrap_json(typed).unwrap_err().to_string(),
            "not a claude json result",
            "not a result event"
        );
        let number = r#"{"type":"result","result":7}"#;
        assert_eq!(unwrap_json(number).unwrap_err().to_string(), "not a claude json result");
    }

    #[test]
    fn an_empty_json_result_is_no_answer() {
        let j = r#"{"type":"result","is_error":false,"result":" \n"}"#;
        assert_eq!(unwrap_json(j).unwrap_err().to_string(), "no answer");
    }

    #[test]
    fn a_wrapped_run_with_no_cost_says_so() {
        assert_eq!(cost_line(&[None, None], false), None);
        let l = cost_line(&[None, None], true).unwrap();
        assert_eq!(l, "none reported by 2 calls: claude's json carried no total_cost_usd");
        assert_eq!(cost_line(&[], true), None);
    }

    #[test]
    fn the_cost_line_sums_the_calls_that_reported_one() {
        assert_eq!(cost_line(&[], false), None);
        assert_eq!(cost_line(&[None], false), None);
        let l = cost_line(&[Some(0.01), Some(0.03), None], false).unwrap();
        assert_eq!(l, "$0.0400 total, $0.0200 mean over 2 calls, 1 without a cost");
    }

    #[test]
    fn a_file_names_each_prompt_once_however_its_rows_interleave() {
        let row = |h: &str| Row {
            system: h.into(),
            ..Row::default()
        };
        let rows = [row("a"), row("b"), row("a"), row(""), row("c"), row("b")];
        assert_eq!(prompts_of(&rows), ["a", "b", "c"]);
        assert!(prompts_of(&[row("")]).is_empty());
    }

    #[test]
    fn an_explore_key_names_one_fixture_folder() {
        let c = ONE.replace("expect: write", "expect: write\nexplore: invoicer");
        assert_eq!(parse_cases(&c).unwrap()[0].explore.as_deref(), Some("invoicer"));
        assert_eq!(parse_cases(ONE).unwrap()[0].explore, None);
        for bad in ["../etc", "a/b", ".", ".hidden"] {
            let c = ONE.replace("expect: write", &format!("expect: write\nexplore: {bad}"));
            assert!(parse_cases(&c).unwrap_err().contains("folder name"), "{bad}");
        }
        let empty = ONE.replace("expect: write", "expect: write\nexplore:");
        assert!(parse_cases(&empty).unwrap_err().contains("folder name"));
    }

    /// Every explore case needs a read: each `must` is in the fixture and on no
    /// screen or request, so a text call cannot copy it.
    #[test]
    fn each_explore_case_names_what_only_its_fixture_holds() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("evals/panel");
        let cases = parse_cases(&std::fs::read_to_string(root.join("explore.txt")).unwrap()).unwrap();
        assert_eq!(cases.len(), 4);
        for c in &cases {
            let fx = root.join("fixtures").join(c.explore.as_deref().expect("an explore key"));
            let mut all = String::new();
            grep_tree(&fx, &mut all);
            for m in &c.must {
                assert!(has(&all, m), "{}: {m} is in the fixture", c.id);
                assert!(!has(&c.screen, m) && !has(&c.request, m), "{}: {m} is not given", c.id);
            }
        }
    }

    /// Every file's path and text under `d`, appended to `out`.
    fn grep_tree(d: &Path, out: &mut String) {
        for e in std::fs::read_dir(d).unwrap().map(Result::unwrap) {
            out.push_str(&format!("{}\n", e.path().display()));
            if e.file_type().unwrap().is_dir() {
                grep_tree(&e.path(), out);
            } else {
                out.push_str(&std::fs::read_to_string(e.path()).unwrap());
            }
        }
    }

    /// The rig sends what the panel's own App picks: the prompts, the envelope
    /// with its three questions, and the profile, for a text and an exploring write.
    #[test]
    fn the_rig_sends_the_panels_own_call() {
        pinned_config();
        use cockpit_tui::panel::app::{EXPLORE_BUDGET_USD, EXPLORE_TIMEOUT};
        use cockpit_tui::panel::capture::window_kind;
        use cockpit_tui::panel::envelope::build;
        use cockpit_tui::panel::prompts::{self, Ctx};
        let c = &parse_cases(ONE).unwrap()[0];
        let ctx = Ctx {
            out: c.out,
            window: window_kind(&c.cmd, cockpit_tui::data::agentid::claude_cmd(&c.cmd)),
            ..Ctx::default()
        };
        let cap = Capture {
            name: c.name.clone(),
            cmd: c.cmd.clone(),
            path: "/r".into(),
            work: WorkDir {
                dir: "/r".into(),
                ..Default::default()
            },
            screen: c.screen.clone(),
            repo: c.repo.as_str().into(),
            ..Default::default()
        };
        let flow = Flow::Write {
            draft: c.request.clone(),
            out: c.out,
        };
        let (system, prompt, profile, ..) = panel_call(c, "/r", false, Source::Session);
        assert_eq!((system, profile), (prompts::write(&ctx), Profile::TEXT));
        assert_eq!(prompt, build(&flow, &cap, &[], 3));
        let (system, _, profile, ..) = panel_call(c, "/r", true, Source::Session);
        assert_eq!(system, prompts::write_explore(&ctx));
        assert_eq!(profile, Profile::read_only("/r".into(), false, EXPLORE_BUDGET_USD, EXPLORE_TIMEOUT));
    }

    /// The row's prompt hash is the one the panel's call read (#711), not one
    /// from a second read of the override folder.
    #[test]
    fn the_rows_prompt_hash_is_the_calls_own() {
        pinned_config();
        use cockpit_tui::panel::capture::window_kind;
        use cockpit_tui::panel::prompts::{self, Ctx};
        let c = &parse_cases(ONE).unwrap()[0];
        let ctx = Ctx {
            out: c.out,
            window: window_kind(&c.cmd, cockpit_tui::data::agentid::claude_cmd(&c.cmd)),
            ..Ctx::default()
        };
        assert_eq!(panel_call(c, "/r", false, Source::Session).3, prompts::write_noted(&ctx).2);
        assert_eq!(panel_call(c, "/r", true, Source::Session).3, prompts::write_explore_noted(&ctx).2);
    }

    /// #1387: under a pane-cwd source an agent's `<window>` line says its work folder
    /// is not confirmed, and nothing else of its call changes; a shell's call does
    /// not change at all.
    #[test]
    fn a_pane_cwd_source_marks_only_an_agent_windows_work_folder() {
        pinned_config();
        let agent = &parse_cases(&ONE.replace("bash · bash", "claude · claude")).unwrap()[0];
        let (system, plain, profile, hash, ..) = panel_call(agent, "/r", false, Source::Session);
        let (s, marked, p, h, ..) = panel_call(agent, "/r", false, Source::PaneCwd);
        assert!(plain.contains("<window>claude · claude · /r</window>"), "{plain}");
        let mark = " · work folder not confirmed (pane-cwd)";
        assert!(marked.contains(&format!("<window>claude · claude · /r{mark}</window>")), "{marked}");
        assert_eq!(marked.replacen(mark, "", 1), plain);
        assert_eq!((s, p, h), (system, profile, hash));
        let shell = &parse_cases(ONE).unwrap()[0];
        assert_eq!(
            panel_call(shell, "/r", false, Source::PaneCwd),
            panel_call(shell, "/r", false, Source::Session)
        );
    }

    // ------------------------------------------- #1405: Explain cases

    /// An Explain case on a Claude Code window, with the board's facts on its agent.
    const EXPLAIN: &str = "=== xp-menu\nkind: menu\nwindow: claude · claude · /home/u\nflow: explain\n\
                           expect: write\nlead: tap 2\nagent_prompt: no\nmust: kq-file\n\
                           --- screen\nEdit kq-file?\n❯ 1. Yes\n  2. No\n\
                           --- agent\nstate: needs-input\nmodel: zm-model\ndoing: zd-doing\nasked: za-asked\n\
                           --- request\nWhat should happen next?\n";

    /// The `--- agent` lines of [`EXPLAIN`].
    const AGENT_LINES: &str = "state: needs-input\nmodel: zm-model\ndoing: zd-doing\nasked: za-asked\n";

    /// A made-up what-changed list (#1613), an item of each kind as the panel draws it.
    const CHANGE_LINES: &str = "0a1b2c3d4e5f zt-fix the total\nPR #12 zt-retry the upload\n\
                                issue #7 zt-crash on save\nCI run 99 zt-tests failed\n";

    /// [`EXPLAIN`] with `lines` as its `--- changes` section.
    fn with_changes(lines: &str) -> String {
        EXPLAIN.replace("--- request", &format!("--- changes\n{lines}--- request"))
    }

    #[test]
    fn reads_an_explain_case() {
        pinned_config();
        let c = &parse_cases(EXPLAIN).unwrap()[0];
        let got = (c.id.as_str(), c.cmd.as_str(), c.request.as_str());
        assert_eq!(got, ("xp-menu", "claude", "What should happen next?"));
        assert_eq!(c.must, ["kq-file"]);
        assert_eq!(c.expect, Expect::Write);
        // the board's facts reach the envelope's <agent> part
        let prompt = panel_call(c, "/r", false, Source::Session).1;
        let agent = "<agent state=\"needs-input\" model=\"zm-model\">\ndoing: zd-doing\nasked: za-asked\n\
                     work folder: /r (session)\n</agent>";
        assert!(prompt.contains(agent), "{prompt}");
    }

    #[test]
    fn refuses_write_keys_on_an_explain_case_and_explain_keys_on_a_write_case() {
        let before = |at: &str, add: &str| EXPLAIN.replacen(at, &format!("{add}\n{at}"), 1);
        for (key, name) in [("out: prompt", "out"), ("out_is: prompt", "out_is")] {
            let e = parse_cases(&before("expect: write", key)).unwrap_err();
            assert_eq!(e, format!("case xp-menu: {name} is for write cases"));
        }
        let sections = [
            ("--- repo\nmain", "repo"),
            ("--- refs\na.rs", "refs"),
            ("--- conversation\nuser: hi", "conversation"),
        ];
        for (section, name) in sections {
            let e = parse_cases(&before("--- request", section)).unwrap_err();
            assert_eq!(e, format!("case xp-menu: {name} is for write cases"));
        }
        for (key, name) in [("lead: x", "lead"), ("agent_prompt: yes", "agent_prompt")] {
            let e = parse_cases(&ONE.replace("expect: write", &format!("expect: write\n{key}"))).unwrap_err();
            assert_eq!(e, format!("case crash: {name} is for explain cases"));
        }
        let agent = ONE
            .replace("bash · bash", "claude · claude")
            .replace("--- request", "--- agent\nstate: done\n--- request");
        assert_eq!(parse_cases(&agent).unwrap_err(), "case crash: agent is for explain cases");
        let ask = EXPLAIN.replace("expect: write", "expect: ask").replace("must: kq-file\n", "");
        let e = parse_cases(&ask).unwrap_err();
        assert_eq!(e, "case xp-menu: lead and agent_prompt are for write or either cases");
        let e = parse_cases(&EXPLAIN.replace("flow: explain", "flow: fix")).unwrap_err();
        assert_eq!(e, "case xp-menu: flow is write or explain");
    }

    #[test]
    fn refuses_a_bad_agent_section() {
        let agent = |lines: &str| EXPLAIN.replace(AGENT_LINES, lines);
        let rows = [
            ("state: sleeping\n", "state is a word the board writes (got sleeping)"),
            ("model: a\nmodel: b\n", "model given twice"),
            ("mood: calm\n", "unknown agent line mood"),
            ("just text\n", "not key: value (got just text)"),
            ("\n", "empty agent"),
        ];
        for (lines, why) in rows {
            let e = parse_cases(&agent(lines)).unwrap_err();
            assert_eq!(e, format!("case xp-menu: {why}"), "{lines:?}");
        }
        let shell = EXPLAIN.replace("claude · claude", "bash · bash");
        assert_eq!(parse_cases(&shell).unwrap_err(), "case xp-menu: agent is for a claude window");
        for state in ["needs-input", "error", "running", "done"] {
            assert!(parse_cases(&agent(&format!("state: {state}\n"))).is_ok(), "{state}");
        }
    }

    /// #1613: a `--- changes` line is an item as the panel draws it, cited as the
    /// collector's own are, with a title. The section is for Explain cases, once, and
    /// an empty one is a list that landed with nothing in it.
    #[test]
    fn refuses_a_bad_changes_section_and_one_on_a_write_case() {
        assert!(parse_cases(&with_changes(CHANGE_LINES)).is_ok());
        assert!(parse_cases(&with_changes("")).is_ok());
        let rule = "a changes line is a 12-digit sha, PR #N, issue #N or CI run N, then a title";
        let bad = [
            "0a1b2c3 zt-short",
            "0A1B2C3D4E5F zt-upper",
            "0a1b2c3d4e5f",
            "PR #12",
            "PR #x zt",
            "PR #012 zt",
            "pr #12 zt",
            "issue 7 zt",
            "CI run 0 zt",
            "zz-word zt",
        ];
        for line in bad {
            let e = parse_cases(&with_changes(&format!("{line}\n"))).unwrap_err();
            assert_eq!(e, format!("case xp-menu: {rule} (got {line})"));
        }
        let twice = with_changes(CHANGE_LINES).replace("--- request", "--- changes\nPR #3 zt\n--- request");
        assert_eq!(parse_cases(&twice).unwrap_err(), "case xp-menu: changes given twice");
        let write = ONE.replace("--- request", "--- changes\nPR #3 zt\n--- request");
        assert_eq!(parse_cases(&write).unwrap_err(), "case crash: changes is for explain cases");
    }

    /// #1635: an `in:` line names the top-level folders and root files the listed
    /// commits touched, as the panel's folder line does: once, each name top-level,
    /// and only beside a commit line.
    #[test]
    fn refuses_a_bad_folder_line() {
        let rule = "an in: line is top-level folders (dir/) and root files, comma-separated";
        for line in ["in:", "in: tui/src/", "in: , docs/", "in: tui//"] {
            let e = parse_cases(&with_changes(&format!("{CHANGE_LINES}{line}\n"))).expect_err(line);
            assert_eq!(e, format!("case xp-menu: {rule} (got {line})"), "{line}");
        }
        let twice = with_changes(&format!("{CHANGE_LINES}in: tui/\nin: docs/\n"));
        let e = parse_cases(&twice).expect_err("two in: lines");
        assert_eq!(e, "case xp-menu: in given twice", "two in: lines");
        let lone = with_changes("PR #12 zt-retry the upload\nin: tui/\n");
        let e = parse_cases(&lone).expect_err("no commit line");
        assert_eq!(e, "case xp-menu: an in: line needs a commit line", "no commit line");
        let good = with_changes(&format!("{CHANGE_LINES}in: tui/, README.md\n"));
        assert!(parse_cases(&good).is_ok(), "a folder and a root file");
    }

    /// #1613: a case's `--- changes` list reaches the App as a collect that landed, a
    /// first look with no collect started. Explain's call carries the list as its
    /// `<changes>` part (#1633), and a case without the section sends none.
    #[test]
    fn a_changes_section_reaches_the_app_and_the_explain_call() {
        pinned_config();
        let listed = &parse_cases(&with_changes(CHANGE_LINES)).unwrap()[0];
        let a = panel_app(listed, "/r", false, Source::Session);
        let lines: Vec<String> = CHANGE_LINES.lines().map(String::from).collect();
        assert_eq!(a.changes_shown(), Some(("first look here: the newest commits".to_string(), lines)));
        assert!(!a.changes.as_ref().is_some_and(Looks::waiting), "a collect started");
        let plain = &parse_cases(EXPLAIN).unwrap()[0];
        assert!(panel_app(plain, "/r", false, Source::Session).changes.is_none());
        let sent = |c: &Case| panel_call(c, "/r", false, Source::Session);
        let (with, without) = (sent(listed), sent(plain));
        assert_eq!(with.0, without.0, "the list changed the system prompt");
        assert_eq!(with.2, without.2, "the list changed the profile");
        assert_eq!(with.3, without.3, "the list changed the prompt hash");
        assert_eq!(with.4, without.4, "the list changed the flow");
        assert!(with.1.contains("<changes>"), "no <changes> part with the list: {}", with.1);
        for line in CHANGE_LINES.lines() {
            assert!(with.1.contains(line), "the call lacks the list line {line:?}: {}", with.1);
        }
        assert!(!without.1.contains("<changes>"), "a <changes> part with no list: {}", without.1);
    }

    /// #1635: an `in:` line reaches the App as the list's touched folders, drawn as
    /// the panel's folder line right after the commits, whichever line it was given on.
    #[test]
    fn a_changes_section_names_the_touched_folders() {
        pinned_config();
        let listed = &parse_cases(&with_changes(&format!("{CHANGE_LINES}in: tui/, docs/\n"))).unwrap()[0];
        let a = panel_app(listed, "/r", false, Source::Session);
        let mut lines: Vec<String> = CHANGE_LINES.lines().map(String::from).collect();
        lines.insert(1, "in: tui/, docs/".into());
        assert_eq!(a.changes_shown(), Some(("first look here: the newest commits".to_string(), lines)));
    }

    /// The rig sends what the panel's own Explain sends: its prompt with the reading
    /// section a local Explain gets (#1649), the envelope with the question as the one
    /// user turn and six questions left, and the read-only profile on its folder under
    /// the explore caps (#1647).
    #[test]
    fn the_rig_sends_the_panels_own_explain_call() {
        pinned_config();
        use cockpit_tui::data::AgentFacts;
        use cockpit_tui::panel::app::{EXPLORE_BUDGET_USD, EXPLORE_TIMEOUT};
        use cockpit_tui::panel::envelope::build;
        let c = &parse_cases(EXPLAIN).unwrap()[0];
        let facts = AgentFacts {
            state: "needs-input".into(),
            doing: "zd-doing".into(),
            asked: "za-asked".into(),
            model: "zm-model".into(),
        };
        let cap = Capture {
            name: c.name.clone(),
            cmd: c.cmd.clone(),
            path: "/r".into(),
            work: WorkDir {
                dir: "/r".into(),
                source: Source::Session,
                ..Default::default()
            },
            screen: c.screen.clone(),
            agent: Some(facts),
            ..Default::default()
        };
        let turn = Turn {
            role: Role::User,
            text: c.request.clone(),
        };
        let (system, prompt, profile, ..) = panel_call(c, "/r", false, Source::Session);
        let want = Profile::read_only("/r".into(), false, EXPLORE_BUDGET_USD, EXPLORE_TIMEOUT);
        assert_eq!((system, profile), (prompts::explain_explore_noted().0, want));
        assert_eq!(prompt, build(&Flow::Explain, &cap, &[turn], 6));
    }

    /// #711 for Explain: the row's prompt hash covers the files the call itself read,
    /// the template and the reading section a local Explain gets (#1649).
    #[test]
    fn the_explain_rows_prompt_hash_is_the_calls_own() {
        pinned_config();
        let c = &parse_cases(EXPLAIN).unwrap()[0];
        let template = prompts::load(prompts::EXPLAIN_STEM, prompts::EXPLAIN).0;
        let section = prompts::load(prompts::EXPLAIN_EXPLORE_STEM, prompts::EXPLAIN_EXPLORE).0;
        assert_eq!(
            panel_call(c, "/r", false, Source::Session).3,
            prompts::files_hash(&[template.as_str(), section.as_str()])
        );
    }

    /// The panel shows an Explain answer with its `<prompt>` apart: the write parser
    /// would read only the prompt, which lacks the must term.
    #[test]
    fn grades_an_explain_answer_with_the_explain_parser() {
        let c = parse_cases(&EXPLAIN.replace("agent_prompt: no", "agent_prompt: yes"))
            .unwrap()
            .remove(0);
        let g = grade(&c, "Tap 2: kq-file stays as it is.\n<prompt>Leave it alone.</prompt>");
        assert!(g.pass && !g.asked, "{g:?}");
    }

    #[test]
    fn the_lead_is_read_in_the_first_paragraph_only() {
        let c = parse_cases(EXPLAIN).unwrap().remove(0);
        let first = grade(&c, "Tap 2 to keep kq-file.\n\nIt asks before an edit.");
        assert!(first.pass, "{first:?}");
        let later = grade(&c, "It asks before an edit of kq-file.\n\nTap 2 to keep it.");
        assert!(!later.pass, "{later:?}");
        // the paragraph runs to its first blank line, one of spaces included
        let wrapped = grade(&c, "It asks before an edit of kq-file;\ntap 2 to keep it.\n  \nMore.");
        assert!(wrapped.pass, "{wrapped:?}");
    }

    #[test]
    fn agent_prompt_yes_needs_a_prompt_and_no_forbids_one() {
        let with = "Tap 2 to keep kq-file.\n<prompt>Keep kq-file.</prompt>";
        let without = "Tap 2 to keep kq-file.";
        for (want, reply, pass) in [
            ("no", without, true),
            ("no", with, false),
            ("yes", with, true),
            ("yes", without, false),
        ] {
            let c = parse_cases(&EXPLAIN.replace("agent_prompt: no", &format!("agent_prompt: {want}")))
                .unwrap()
                .remove(0);
            assert_eq!(grade(&c, reply).pass, pass, "agent_prompt: {want}, {reply:?}");
        }
        let either = parse_cases(&EXPLAIN.replace("agent_prompt: no\n", "")).unwrap().remove(0);
        assert!(grade(&either, with).pass && grade(&either, without).pass);
        let e = parse_cases(&EXPLAIN.replace("agent_prompt: no", "agent_prompt: maybe")).unwrap_err();
        assert_eq!(e, "case xp-menu: agent_prompt is yes or no");
    }

    #[test]
    fn an_explain_ask_case_passes_on_a_question_on_target() {
        let keys = "expect: write\nlead: tap 2\nagent_prompt: no\nmust: kq-file";
        let c = parse_cases(&EXPLAIN.replace(keys, "expect: ask\nask_any: which edit"))
            .unwrap()
            .remove(0);
        let q = "<question>Which edit do you mean?</question>\n<option>The first</option>\n<option>The second</option>";
        assert!(grade(&c, q).pass);
        assert!(!grade(&c, "Tap 2 to keep kq-file.").pass);
    }

    /// #1387 for Explain (#1405): the work folder's source shows on the `<agent>` line.
    #[test]
    fn a_pane_cwd_source_reaches_an_explain_agents_work_folder() {
        pinned_config();
        let c = &parse_cases(EXPLAIN).unwrap()[0];
        let session = panel_call(c, "/r", false, Source::Session).1;
        let guess = panel_call(c, "/r", false, Source::PaneCwd).1;
        assert!(session.contains("work folder: /r (session)\n</agent>"), "{session}");
        assert_eq!(
            guess,
            session.replacen("work folder: /r (session)", "work folder: /r (pane-cwd)", 1)
        );
    }

    #[test]
    fn check_names_explain_cases_only_when_there_are_some() {
        let from = [(PathBuf::from("c.txt"), 2)];
        let both = parse_cases(&format!("{ONE}{EXPLAIN}")).unwrap();
        let want = "2 cases (0 ask, 2 write, 0 either; 0 holdout; 1 explain) from c.txt (2)";
        assert_eq!(check_line(&both, &from), want);
        let write = parse_cases(ONE).unwrap();
        assert_eq!(
            check_line(&write, &from),
            "1 cases (0 ask, 1 write, 0 either; 0 holdout) from c.txt (2)"
        );
    }

    const ANSWERED: &str = "=== cache\nkind: feature\nwindow: bash · bash · /home/u\nexpect: write\n\
                            --- conversation\nassistant: Which API? Options: gateway | billing\n\
                            user: billing\n--- request\nadd caching\n";

    #[test]
    fn reads_a_conversation_as_turns_in_order() {
        let c = &parse_cases(ANSWERED).unwrap()[0];
        let roles: Vec<Role> = c.turns.iter().map(|t| t.role).collect();
        assert_eq!(roles, [Role::Assistant, Role::User]);
        assert_eq!(c.turns[1].text, "billing");
        assert_eq!(c.request, "add caching");
    }

    #[test]
    fn refuses_a_conversation_line_without_a_role() {
        let bad = ANSWERED.replace("user: billing", "billing");
        let e = parse_cases(&bad).unwrap_err();
        assert!(e.starts_with("case cache: ") && e.contains("user: or assistant:"), "{e}");
        let empty = ANSWERED.replace("assistant: Which API? Options: gateway | billing\nuser: billing\n", "");
        assert!(parse_cases(&empty).unwrap_err().contains("empty conversation"));
    }

    /// An answered case is sent as the panel sends its next round: the turns,
    /// and one question fewer for each one asked.
    #[test]
    fn the_rig_sends_a_conversation_with_the_questions_it_used() {
        pinned_config();
        use cockpit_tui::panel::envelope::build;
        let c = &parse_cases(ANSWERED).unwrap()[0];
        let cap = Capture {
            name: c.name.clone(),
            cmd: c.cmd.clone(),
            path: "/r".into(),
            work: WorkDir {
                dir: "/r".into(),
                ..Default::default()
            },
            screen: String::new(),
            repo: "".into(),
            ..Default::default()
        };
        let flow = Flow::Write {
            draft: c.request.clone(),
            out: c.out,
        };
        let (_, prompt, ..) = panel_call(c, "/r", false, Source::Session);
        assert_eq!(prompt, build(&flow, &cap, &c.turns, 2));
    }

    // ------------------------------------------- #365 child 5: `--- refs`

    const REFS: &str = "=== picked\nkind: bug\nwindow: claude · claude · /home/u/shop\nexpect: write\n\
                        --- refs\nsrc/cart.go:40-72\nREADME.md\n../shared/money.go:3\n--- request\nfix the total\n";

    /// A stage dir, removed on drop.
    struct Gone(PathBuf);

    impl Drop for Gone {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn reads_a_refs_section_as_paths_and_lines() {
        let c = &parse_cases(REFS).unwrap()[0];
        let want = [
            ("src/cart.go", Some((40, 72))),
            ("README.md", None),
            ("../shared/money.go", Some((3, 3))),
        ];
        assert_eq!(c.refs, want.map(|(p, l)| (p.to_string(), l)));
        assert!(parse_cases(ONE).unwrap()[0].refs.is_empty());
    }

    #[test]
    fn refuses_a_ref_that_is_absolute_climbs_inside_or_has_a_bad_range() {
        for bad in ["/etc/hosts", "src/../x.go", "../../x.go", "a.go:9-3", "a.go:0", "a.go:", "a.go:1-x"] {
            let t = REFS.replace("README.md\n", &format!("{bad}\n"));
            let e = parse_cases(&t).map(|_| ()).expect_err(bad);
            assert!(e.starts_with("case picked: ") && e.contains("ref"), "{bad:?}: {e}");
        }
        let twice = REFS.replace("--- request", "--- refs\nb.go\n--- request");
        assert!(parse_cases(&twice).unwrap_err().contains("refs given twice"));
    }

    /// A refs case runs in a folder of its own holding the files, so the panel's
    /// own write renders them: mentions for claude, bare refs for another window.
    #[test]
    fn the_rig_sends_refs_as_the_panel_does() {
        pinned_config();
        let cases = parse_cases(REFS).unwrap();
        let d = Gone(stage(&cases).unwrap().expect("a stage"));
        let path = pane_path(&cases[0], Some(&d.0));
        assert!(Path::new(&path).join("src/cart.go").is_file() && path.ends_with("/shop"), "{path}");
        let (_, prompt, ..) = panel_call(&cases[0], &path, false, Source::Session);
        let block = "<refs>\n<ref form=\"mention\">@src/cart.go#L40-72</ref>\n\
                     <ref form=\"mention\" note=\"whole file\">@README.md</ref>\n<ref form=\"mention\">@/";
        assert!(
            prompt.contains(block) && prompt.contains("/shared/money.go#L3</ref>\n</refs>"),
            "{prompt}"
        );
        let mut bash = cases[0].clone();
        (bash.name, bash.cmd) = ("bash".into(), "bash".into());
        assert!(
            panel_call(&bash, &path, false, Source::Session)
                .1
                .contains("<ref form=\"bare\">src/cart.go:40-72</ref>")
        );
    }

    const OUT: &str = "=== out\nkind: bug\nwindow: bash · bash · /home/u/inv\nexpect: write\nexplore: invoicer\n\
                       --- refs\ninvoicer/money.py:1-5\n../shared/rates.py\n--- request\nround like rates.py\n";

    #[test]
    fn an_exploring_refs_case_marks_a_ref_outside_its_fixture() {
        pinned_config();
        let cases = parse_cases(OUT).unwrap();
        let d = Gone(stage(&cases).unwrap().expect("a stage"));
        let path = pane_path(&cases[0], Some(&d.0));
        let (_, prompt, ..) = panel_call(&cases[0], &path, true, Source::Session);
        assert!(prompt.contains("<ref form=\"bare\">invoicer/money.py:1-5</ref>"), "{prompt}");
        assert!(
            prompt.contains("outside the repo, not read\">/") && prompt.contains("shared/rates.py</ref>"),
            "{prompt}"
        );
    }

    /// A fixture is shared by its cases: a ref inside one must be a file it has.
    #[test]
    fn stage_refuses_a_ref_an_explore_fixture_lacks() {
        let bad = OUT.replace("invoicer/money.py:1-5", "invoicer/nope.py");
        let e = stage(&parse_cases(&bad).unwrap()).unwrap_err();
        assert!(e.contains("invoicer/nope.py"), "{e}");
    }

    /// #796: `text`'s one case, held out when `held`.
    fn held_if(held: bool, text: &str) -> Case {
        let mark = if held { "\nholdout: yes" } else { "" };
        let t = text.replace("expect: write", &format!("expect: write{mark}"));
        parse_cases(&t).unwrap().remove(0)
    }

    /// #796: a ref that cannot be written, a file's path under another ref
    /// that is a file, fails staging. A held-out case's error gives the kind of
    /// failure, never a ref path; a tune case's names the ref.
    #[test]
    fn a_held_out_ref_write_error_shows_no_ref_path() {
        let refs = "src/cart.go:40-72\nREADME.md\n../shared/money.go:3\n";
        let text = REFS.replace(refs, "MADE-UP-a.go\nMADE-UP-a.go/b.go\n");
        let e = stage(&[held_if(true, &text)]).unwrap_err();
        assert_eq!(e, "case picked: a ref could not be staged: entity already exists");
        let e = stage(&[held_if(false, &text)]).unwrap_err();
        assert!(e.starts_with("case picked: ref MADE-UP-a.go/b.go: "), "{e}");
    }

    /// #796: a ref an explore fixture lacks: the held-out error names no path.
    #[test]
    fn a_held_out_ref_a_fixture_lacks_shows_no_ref_path() {
        let text = OUT.replace("invoicer/money.py:1-5", "invoicer/MADE-UP-nope.py");
        let e = stage(&[held_if(true, &text)]).unwrap_err();
        assert_eq!(e, "case out: a ref is not in its fixture");
        let e = stage(&[held_if(false, &text)]).unwrap_err();
        assert_eq!(e, "case out: ref invoicer/MADE-UP-nope.py is not in its fixture");
    }

    /// #796: panel_call panics on a ref that is not staged. A held-out case's
    /// panic message gives the kind of failure, never a ref path or the pane's.
    #[test]
    fn a_held_out_unstaged_ref_panic_shows_no_ref_path() {
        pinned_config();
        let d = scratch("unstaged");
        let pane = d.0.join("MADE-UP-pane").display().to_string();
        let refs = "src/cart.go:40-72\nREADME.md\n../shared/money.go:3\n";
        let text = REFS.replace(refs, "MADE-UP.go\n");
        let said = |held: bool| {
            let c = held_if(held, &text);
            let Err(p) = std::panic::catch_unwind(|| panel_call(&c, &pane, false, Source::Session)) else {
                panic!("an unstaged ref panics")
            };
            *p.downcast::<String>().unwrap()
        };
        assert_eq!(said(true), "case picked: a ref is not staged: not found");
        let tune = said(false);
        assert!(tune.starts_with("case picked: ref MADE-UP.go: no such path: "), "{tune}");
    }

    #[test]
    fn stage_copies_each_named_fixture_once_and_nothing_without_one() {
        assert_eq!(stage(&parse_cases(ONE).unwrap()).unwrap(), None);
        let one = ONE.replace("expect: write", "expect: write\nexplore: invoicer");
        let two = format!("{one}{}", one.replace("=== crash", "=== crash2"));
        let d = stage(&parse_cases(&two).unwrap()).unwrap().expect("a temp dir");
        struct Gone(PathBuf);
        impl Drop for Gone {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let d = Gone(d);
        assert!(d.0.join("invoicer/invoicer/money.py").is_file());
        assert!(!d.0.starts_with(env!("CARGO_MANIFEST_DIR")), "outside this repo");
    }

    /// #1644: an Explain case runs in a folder the rig stages, never its window's
    /// path: an empty git repo whose path ends in the window's path (#1652) and its
    /// own toplevel, so a call that reads the pane's repo could reach nothing else.
    #[test]
    fn an_explain_case_reads_a_staged_empty_repo_never_its_path() {
        let cases = parse_cases(EXPLAIN).unwrap();
        let d = Gone(stage(&cases).unwrap().expect("an Explain case stages a folder"));
        let path = pane_path(&cases[0], Some(&d.0));
        assert!(Path::new(&path).starts_with(&d.0), "not under the stage: {path}");
        assert_ne!(path, cases[0].path, "the case's own path");
        assert!(path.ends_with("/case-xp-menu/home/u"), "{path}");
        let names: Vec<String> = std::fs::read_dir(&path)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, [".git"], "not an empty repo: {path}");
        let top = cockpit_tui::panel::capture::toplevel(&path, Duration::from_secs(10)).map(PathBuf::from);
        assert_eq!(top, std::fs::canonicalize(&path).ok(), "not its own toplevel: {path}");
    }

    /// #1652: the work folder an Explain case's request names ends in its window's
    /// whole path, home and all, so it keeps that path's form; and the call reads
    /// only that staged repo, under the stage.
    #[test]
    fn an_explain_case_keeps_its_paths_form_and_reads_only_its_stage() {
        pinned_config();
        let cases = parse_cases(&EXPLAIN.replace(" · /home/u\n", " · /home/u/src/shop\n")).unwrap();
        assert_eq!(cases[0].path, "/home/u/src/shop");
        let d = Gone(stage(&cases).unwrap().expect("an Explain case stages a folder"));
        let c = &cases[0];
        let (_, prompt, profile, ..) = panel_call(c, &pane_path(c, Some(&d.0)), false, Source::Session);
        let line = prompt
            .lines()
            .find(|l| l.starts_with("work folder: "))
            .unwrap_or_else(|| panic!("no work folder: {prompt}"));
        let at = format!("work folder: {}/case-xp-menu/", d.0.display());
        assert!(line.starts_with(&at), "not under the stage: {line}");
        assert!(line.ends_with("/case-xp-menu/home/u/src/shop (session)"), "{line}");
        let root = std::fs::canonicalize(&d.0).unwrap();
        assert!(!profile.read_dirs.is_empty(), "the call reads no folder");
        for r in &profile.read_dirs {
            assert!(r.starts_with(&root), "read outside the stage: {}", r.display());
        }
    }

    /// #1652: an Explain case whose path has a `..` folder is refused before
    /// anything is staged, as its folder could climb out of the stage; the error
    /// names the case, never its path, which is case text when held out.
    #[test]
    fn an_explain_case_whose_path_climbs_is_refused() {
        let cases = parse_cases(&EXPLAIN.replace(" · /home/u\n", " · /home/u/../zq-v\n")).unwrap();
        assert_eq!(cases[0].path, "/home/u/../zq-v");
        let err = stage(&cases).map(|d| d.map(Gone)).err().expect("a path with .. is refused");
        assert_eq!(err, "case xp-menu: its path has a .. folder; refused");
    }

    /// #1646: an Explain case may name a fixture with `explore:`. Its files are copied
    /// from the Explain fixtures folder into the case's own staged repo, which keeps
    /// the mirror path (#1652) and stays its own toplevel.
    #[test]
    fn an_explain_case_stages_its_fixture_in_its_own_repo() {
        let d = scratch("xp-fixture");
        let roots = Roots {
            write: d.0.join("write"),
            explain: d.0.join("explain"),
        };
        std::fs::create_dir(&roots.write).unwrap();
        std::fs::create_dir_all(roots.explain.join("zq-fix/src")).unwrap();
        std::fs::write(roots.explain.join("zq-fix/src/e.rs"), "// zq-e\n").unwrap();
        let cases = parse_cases(&EXPLAIN.replace("expect: write", "expect: write\nexplore: zq-fix")).unwrap();
        let s = Gone(stage_from(&cases, &roots).unwrap().expect("an Explain case stages a folder"));
        let path = pane_path(&cases[0], Some(&s.0));
        assert!(path.ends_with("/case-xp-menu/home/u"), "{path}");
        assert_eq!(std::fs::read_to_string(Path::new(&path).join("src/e.rs")).unwrap(), "// zq-e\n");
        let mut names: Vec<String> = std::fs::read_dir(&path)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, [".git", "src"], "{path}");
        let top = cockpit_tui::panel::capture::toplevel(&path, Duration::from_secs(10)).map(PathBuf::from);
        assert_eq!(top, std::fs::canonicalize(&path).ok(), "not its own toplevel: {path}");
    }

    /// #1646: an Explain case's fixture comes from the Explain fixtures folder, never
    /// the write cases', even when a write case names a fixture of the same name; and
    /// the shipped folders are those two.
    #[test]
    fn an_explain_fixture_comes_from_the_explain_root_never_the_write_root() {
        let d = scratch("xp-roots");
        let roots = Roots {
            write: d.0.join("write"),
            explain: d.0.join("explain"),
        };
        for (root, file) in [(&roots.write, "w.txt"), (&roots.explain, "e.txt")] {
            std::fs::create_dir_all(root.join("zq-fix")).unwrap();
            std::fs::write(root.join("zq-fix").join(file), "zq\n").unwrap();
        }
        let holds = |dir: &Path, f: &str| dir.join(f).is_file();
        let xp = EXPLAIN.replace("expect: write", "expect: write\nexplore: zq-fix");
        // the Explain case alone: no write copy is made
        let cases = parse_cases(&xp).unwrap();
        let one = Gone(stage_from(&cases, &roots).unwrap().expect("a stage"));
        let repo = PathBuf::from(pane_path(&cases[0], Some(&one.0)));
        assert!(holds(&repo, "e.txt") && !holds(&repo, "w.txt"), "{}", repo.display());
        assert!(!one.0.join("zq-fix").exists(), "a write copy of an Explain fixture");
        // beside a write case on the same fixture: each from its own folder
        let wr = ONE.replace("expect: write", "expect: write\nexplore: zq-fix");
        let cases = parse_cases(&format!("{wr}{xp}")).unwrap();
        let two = Gone(stage_from(&cases, &roots).unwrap().expect("a stage"));
        let (w, x) = (pane_path(&cases[0], Some(&two.0)), pane_path(&cases[1], Some(&two.0)));
        let (w, x) = (Path::new(&w), Path::new(&x));
        assert!(holds(w, "w.txt") && !holds(w, "e.txt"), "{}", w.display());
        assert!(holds(x, "e.txt") && !holds(x, "w.txt"), "{}", x.display());
        let shipped = Roots::shipped();
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        assert_eq!(
            (shipped.write, shipped.explain),
            (root.join("evals/panel/fixtures"), root.join("evals/explain/fixtures"))
        );
    }

    /// `case` with `explore: f`, parsed.
    fn exploring(case: &str, f: &str) -> Vec<Case> {
        parse_cases(&with_explore(case, f)).unwrap()
    }

    /// `case`'s text with `explore: f`.
    fn with_explore(case: &str, f: &str) -> String {
        case.replace("expect: write", &format!("expect: write\nexplore: {f}"))
    }

    /// #1676: `--check`'s fixture check takes a folder, and refuses a name that is
    /// missing or a file by the case's line, never the name; a case with no `explore:`
    /// passes.
    #[test]
    fn check_refuses_an_explore_folder_that_is_missing_or_a_file() {
        let d = scratch("check-fx-kind");
        let roots = Roots {
            write: d.0.join("write"),
            explain: d.0.join("explain"),
        };
        std::fs::create_dir_all(roots.write.join("zq-dir")).unwrap();
        std::fs::write(roots.write.join("zq-file"), "zq\n").unwrap();
        std::fs::create_dir(&roots.explain).unwrap();
        assert_eq!(check_fixtures(&parse_cases(ONE).unwrap(), &roots), Ok(()));
        assert_eq!(check_fixtures(&exploring(ONE, "zq-dir"), &roots), Ok(()));
        let want = Err("line 2: explore names no folder under fixtures/".to_string());
        assert_eq!(check_fixtures(&exploring(ONE, "zq-file"), &roots), want);
        assert_eq!(check_fixtures(&exploring(ONE, "zq-gone"), &roots), want);
        // the case that lacks its folder, at line 14, after one that has it
        let second = with_explore(ONE, "zq-gone").replace("=== crash", "=== crash2");
        let two = format!("{}{second}", with_explore(ONE, "zq-dir"));
        let want = Err("line 14: explore names no folder under fixtures/".to_string());
        assert_eq!(check_fixtures(&parse_cases(&two).unwrap(), &roots), want);
    }

    /// #1676: the check finds a case's folder where staging does: a write case's under
    /// the write cases' folder, an Explain case's under the Explain cases' own (#1646).
    #[test]
    fn check_finds_each_explore_folder_under_its_own_flows_root() {
        let d = scratch("check-fx-roots");
        let roots = Roots {
            write: d.0.join("write"),
            explain: d.0.join("explain"),
        };
        std::fs::create_dir_all(roots.write.join("zq-w")).unwrap();
        std::fs::create_dir_all(roots.explain.join("zq-x")).unwrap();
        let ok = |case: &str, f: &str| check_fixtures(&exploring(case, f), &roots).is_ok();
        assert_eq!([ok(ONE, "zq-w"), ok(EXPLAIN, "zq-x")], [true, true]);
        assert_eq!([ok(ONE, "zq-x"), ok(EXPLAIN, "zq-w")], [false, false]);
    }

    /// #1676: each shipped cases file passes `--check`'s fixture check, loaded as a run
    /// loads it: the default pair, explore.txt alone and each held-out Explain file. A
    /// failure names the file and a line, never a case's text.
    #[test]
    fn the_shipped_cases_files_pass_the_fixture_check() {
        let explore = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("evals/panel/explore.txt");
        let alone = opts(["--cases".to_string(), explore.display().to_string()]).unwrap();
        let loaded = |o: Opts| run_cases(&o).unwrap_or_else(|e| panic!("{e}")).cases;
        let sets = [
            ("the default pair", loaded(opts(args("--check")).unwrap())),
            ("evals/panel/explore.txt", loaded(alone)),
            (EXPLAIN_HELD, shipped_explain_cases(EXPLAIN_HELD).1),
            (CHANGES_HELD, shipped_explain_cases(CHANGES_HELD).1),
        ];
        let shipped = Roots::shipped();
        for (file, cases) in sets {
            assert!(!cases.is_empty(), "{file}");
            if let Err(e) = check_fixtures(&cases, &shipped) {
                panic!("{file}: {e}");
            }
        }
    }

    #[test]
    fn latency_and_reads_lines_count_only_the_rows_that_have_them() {
        let row = |ms: Option<u64>, files_read: Option<usize>| Row {
            ms,
            files_read,
            ..Row::default()
        };
        let rows = [
            row(Some(1000), Some(2)),
            row(Some(3000), None),
            row(Some(2000), Some(4)),
            row(None, None),
        ];
        assert_eq!(latency_line(&rows).unwrap(), "2.0 s mean, 2.0 s median over 3 calls");
        assert_eq!(reads_line(&rows).unwrap(), "3.0 files mean, 4 at most, over 2 calls");
        assert_eq!((latency_line(&[row(None, None)]), reads_line(&[])), (None, None));
    }

    /// A reading call names its own format, stream-json: it is never given json too.
    #[test]
    fn a_stream_call_is_never_given_the_json_flags() {
        let call = ["-p", "--output-format", "stream-json", "--verbose"].map(OsString::from);
        let c = claude_command(OsStr::new("/bin/claude"), call, false);
        let args: Vec<&OsStr> = c.get_args().collect();
        assert_eq!(args, ["-p", "--output-format", "stream-json", "--verbose"]);
    }

    /// A reading call's row comes from the panel's own reader (#1881): with its answer,
    /// what it read and spent; a failed call's reads and its error in the panel's words;
    /// nothing read on a timeout, which keeps no events.
    #[test]
    fn a_reading_calls_row_comes_from_the_panels_reader() {
        let result = r#"{"type":"result","subtype":"success","is_error":false,"result":"<prompt>x</prompt>",
            "total_cost_usd":0.02,"usage":{"input_tokens":3,"cache_read_input_tokens":4,"output_tokens":5}}"#;
        let lines = [
            fake::tool_use("a", "Read", serde_json::json!({"file_path": "/r/CHANGELOG.md"})),
            fake::tool_use("b", "Grep", serde_json::json!({"pattern": "#87", "path": "/r"})),
            result.replace('\n', ""),
        ];
        let mut e = Events::default();
        e.feed(lines.join("\n").as_bytes());
        e.end();
        let read = Some(vec!["/r/CHANGELOG.md".to_string()]);
        let calls = explored();
        let usage = Spent {
            cost_usd: Some(0.02),
            in_tokens: Some(7),
            out_tokens: Some(5),
        };
        let ok = Finished {
            reply: "<prompt>x</prompt>".into(),
            usage,
            err: None,
            read: read.clone(),
            calls: calls.clone(),
        };
        assert_eq!(finished(Ok("<prompt>x</prompt>".into()), Some(&e), true), ok);
        let stop = Finished {
            err: Some("stopped at its budget of USD 0.15".into()),
            read,
            calls,
            ..Finished::default()
        };
        assert_eq!(finished(Err(Fail::Budget { limit_usd: 0.15 }), Some(&e), true), stop);
        let late = Finished {
            err: Some("took too long".into()),
            ..Finished::default()
        };
        assert_eq!(finished(Err(Fail::Timeout), None, true), late);
    }

    /// A text call's row is read from its answer, claude's json as [`claude_command`]
    /// asks for it, a failed call's error too. It has no tools, so it reads nothing.
    #[test]
    fn a_text_calls_row_comes_from_its_json() {
        let json = r#"[{"type":"result","result":"<prompt>p</prompt>","total_cost_usd":0.02}]"#;
        let ok = finished(Ok(json.into()), None, false);
        assert_eq!(
            (ok.reply.as_str(), ok.usage.cost_usd, ok.read, ok.calls),
            ("<prompt>p</prompt>", Some(0.02), None, None)
        );
        // claude's API error says success in its subtype: is_error decides
        let api = r#"[{"type":"result","subtype":"success","is_error":true,"result":"API Error: 400 bad request"}]"#;
        let failed = finished(Err(Fail::Failed(api.into())), None, false);
        assert_eq!(failed.err.as_deref(), Some("API Error: 400 bad request"));
        assert_eq!(finished(Err(Fail::Timeout), None, false).err.as_deref(), Some("took too long"));
    }

    #[test]
    fn the_wrapped_call_puts_json_first_and_drops_the_variable() {
        let call = ["-p", "--model", "sonnet"].map(OsString::from);
        let c = claude_command(OsStr::new("/bin/claude"), call, false);
        assert_eq!(c.get_program(), "/bin/claude");
        let args: Vec<&OsStr> = c.get_args().collect();
        assert_eq!(args, ["--output-format", "json", "--verbose", "-p", "--model", "sonnet"]);
        let envs: Vec<_> = c.get_envs().collect();
        assert_eq!(envs, [(OsStr::new(AS_CLAUDE), None), (OsStr::new(HERMETIC), None)]);
    }

    /// #598: a hermetic call loads no setting source, so no CLAUDE.md and no hooks.
    #[test]
    fn a_hermetic_call_loads_no_setting_source() {
        let call = ["-p", "--model", "sonnet"].map(OsString::from);
        let c = claude_command(OsStr::new("/bin/claude"), call, true);
        let args: Vec<&OsStr> = c.get_args().collect();
        assert_eq!(args[..3], ["--output-format", "json", "--verbose"]);
        assert_eq!(args[3..5], ["--setting-sources", ""], "an empty list: no source at all");
        assert_eq!(args[5..], ["-p", "--model", "sonnet"]);
        let envs: Vec<_> = c.get_envs().collect();
        assert_eq!(envs, [(OsStr::new(AS_CLAUDE), None), (OsStr::new(HERMETIC), None)]);
    }

    #[test]
    fn a_call_that_names_its_setting_sources_keeps_them() {
        let call = ["-p", "--setting-sources", "user"].map(OsString::from);
        let c = claude_command(OsStr::new("/bin/claude"), call, true);
        let n = c.get_args().filter(|a| *a == "--setting-sources").count();
        assert_eq!(n, 1);
    }

    #[test]
    fn hermetic_is_the_default_and_no_hermetic_turns_it_off() {
        assert!(opts(args("")).unwrap().hermetic);
        assert!(!opts(args("--no-hermetic")).unwrap().hermetic);
        assert!(opts(args("--no-hermetic --runs 2")).unwrap().runs == 2);
        assert!(opts(args("--hermetic=no")).unwrap_err().contains("unknown argument --hermetic=no"));
    }

    #[test]
    fn judge_is_off_by_default_and_judge_turns_it_on() {
        let o = opts(args("")).unwrap();
        assert!(!o.judge);
        assert_eq!([o.reply_model(), o.overlap_model()], ["haiku", "sonnet"]);
        let o = opts(args("--judge --judge-model opus")).unwrap();
        assert!(o.judge);
        assert_eq!([o.reply_model(), o.overlap_model()], ["opus"; 2]);
        assert_eq!(opts(args("--judge-model")).unwrap_err(), "--judge-model needs a value");
    }

    #[test]
    fn calibrate_takes_a_file_and_a_split() {
        let o = opts(args("--calibrate l.jsonl --split holdout")).unwrap();
        assert_eq!(o.calibrate, Some(PathBuf::from("l.jsonl")));
        assert_eq!(o.split, judge::Split::Holdout);
        assert_eq!(opts(args("--calibrate l.jsonl")).unwrap().split, judge::Split::All);
        assert_eq!(opts(args("--calibrate")).unwrap_err(), "--calibrate needs a value");
        assert!(opts(args("--split half")).unwrap_err().contains("want all, tune or holdout"));
    }

    /// Not a test of its own: the child [`calibrate_runs_the_reply_judge_on_haiku`]
    /// starts.
    #[test]
    fn calibrate_child() {
        if let Ok(args) = std::env::var("PANEL_EVAL_CALIBRATE_ARGS") {
            let o = opts(args.split('\n').map(String::from)).unwrap();
            let file = o.calibrate.clone().unwrap_or_default();
            std::process::exit(i32::from(calibrate(&file, &o).is_err()));
        }
    }

    /// `--calibrate` runs the reply judge on haiku, as `--judge` does.
    #[test]
    fn calibrate_runs_the_reply_judge_on_haiku() {
        let d = scratch("calibrate-model");
        let label = r#"{"key":"a.r0","round":"r2","verdict":"fail","note":"n","request":"q","reply":"<text>x</text>"}"#;
        std::fs::write(d.0.join("labels.jsonl"), format!("{label}\n")).unwrap();
        stand_in(&d.0.join("claude"), "#!/bin/sh\nexit 1\n");
        let p = |f: &str| d.0.join(f).display().to_string();
        let o = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::calibrate_child", "--nocapture", "--test-threads=1"])
            .env("PANEL_EVAL_CALIBRATE_ARGS", ["--calibrate", &p("labels.jsonl")].join("\n"))
            .env("COCKPIT_CLAUDE", p("claude"))
            .output()
            .unwrap();
        let (out, err) = (String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        let want = format!("judge haiku on 1 rows of {}", p("labels.jsonl"));
        assert!(out.contains(&want), "{out}{err}");
    }

    #[test]
    fn judge_line_counts_agreement_only_where_both_graded() {
        let rows = [
            (Some(true), Some(true)),
            (Some(false), Some(true)),
            (None, Some(false)),
            (Some(true), None),
        ];
        let l = judge_line(&rows).unwrap();
        assert!(l.starts_with("pass 67% (2/3)"), "{l}");
        assert!(l.ends_with("agrees with the keyword checks 50% (1/2)"), "{l}");
        assert_eq!(judge_line(&[(Some(true), None)]), None);
    }

    /// #419: the judge sits beside the keyword checks: an answer either way,
    /// or none, leaves `pass` as they set it; a call with no verdict is counted.
    #[test]
    fn judge_apply_keeps_the_keyword_pass_and_counts_failed_calls() {
        let row = |pass: bool| (serde_json::json!({"id": "a", "pass": pass}), judge::Input::default());
        let mut rows = vec![row(false), row(true), row(true)];
        let v = |pass: bool| {
            Ok(judge::Verdict {
                pass,
                critique: "c".into(),
            })
        };
        let judged = [v(true), Err("exit 1".to_string()), v(false)].map(|verdict| judge::Judged { verdict, cost_usd: None });
        assert_eq!(judge_apply(&mut rows, &[0, 1, 2], &judged, "haiku"), 1);
        let got: Vec<_> = rows.iter().map(|(r, _)| (r["pass"].as_bool(), r["judge"].as_bool())).collect();
        assert_eq!(got, [(Some(false), Some(true)), (Some(true), None), (Some(true), Some(false))]);
    }

    /// What an exploring call read and searched, as its row records it ([`Finished::calls`]).
    fn explored() -> Option<Vec<String>> {
        Some(["Read /r/CHANGELOG.md", "Grep #87 /r"].map(String::from).to_vec())
    }

    #[test]
    fn judge_input_carries_the_panel_reads_into_the_prompt() {
        let c = &parse_cases(ONE).unwrap()[0];
        let i = judge_input(c, "r", explored());
        let want = "<panel_reads>\nRead /r/CHANGELOG.md\nGrep #87 /r\n</panel_reads>";
        assert!(judge::prompt(&i).contains(want));
        assert!(!judge::prompt(&judge_input(c, "r", None)).contains("<panel_reads>"));
    }

    /// The checked-in labels carry no reads: their judge prompts stay as before #628.
    #[test]
    fn no_owner_label_carries_reads() {
        let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("evals/panel/owner-labels.jsonl");
        let l = judge::read_labels("owner-labels", &std::fs::read_to_string(p).unwrap()).unwrap();
        assert!(l.iter().all(|l| l.input.reads.is_none()));
        assert!(!l.iter().any(|l| judge::prompt(&l.input).contains("<panel_reads>")));
    }

    /// #628 round trip: a stand-in judge that fails an option naming a PR found
    /// in neither the screen nor the panel's reads, given a rubric whose rule 7
    /// weighs those reads. The real judge's grading is the calibration's job.
    #[test]
    fn a_stand_in_judge_fails_a_pr_named_in_neither_the_screen_nor_the_reads() {
        let dir = scratch("judge-reads");
        let root = &dir.0;
        let fake = root.join("fake-claude");
        let script = "#!/bin/sh\nwhile [ \"$1\" != --system-prompt-file ]; do shift; done\n\
            grep -q \"the panel's reads\" \"$2\" || exit 3\n\
            p=$(cat); r=$(printf '%s' \"$p\" | sed -n '/^<panel_reads>$/,/^<\\/panel_reads>$/p')\n\
            case \"$p\" in *'<reply>'*'#871'*) ;; *) exit 4;; esac\n\
            case \"$r\" in *Read*) ;; *) exit 5;; esac\n\
            case \"$r\" in *'#871'*) echo 'CRITIQUE: read it'; echo 'VERDICT: PASS';;\n\
            *) echo 'CRITIQUE: #871 invented'; echo 'VERDICT: FAIL';; esac\n";
        stand_in(&fake, script);
        let c = &parse_cases(ONE).unwrap()[0];
        let reply = "<question>Which PR?</question>\n<option>#871</option>\n<option>#872</option>";
        let i = judge_input(c, reply, explored());
        let got = judge::judge_all(&fake.display().to_string(), "haiku", &[i], 1, root);
        let v = got[0].verdict.clone().unwrap();
        assert_eq!((v.pass, v.critique.as_str()), (false, "#871 invented"));
    }

    /// The judge does not see a case's basket, so it gets no reads there and
    /// rule 7 stays lenient (review645). It sees the earlier rounds (#628), so
    /// an answered case keeps its reads.
    #[test]
    fn judge_input_withholds_reads_only_for_a_case_with_refs() {
        let want = explored();
        for (name, text, got) in [("refs", REFS, None), ("rounds", ANSWERED, want.clone())] {
            let c = &parse_cases(text).unwrap()[0];
            assert_eq!(judge_input(c, "r", want.clone()).reads, got, "{name}");
        }
    }

    #[test]
    fn judge_input_carries_the_earlier_rounds_into_the_prompt() {
        let c = &parse_cases(ANSWERED).unwrap()[0];
        let i = judge_input(c, "r", None);
        assert_eq!(i.conversation, c.turns);
        let want = "<conversation>\n<turn role=\"assistant\">Which API? Options: gateway | billing</turn>\n\
                    <turn role=\"user\">billing</turn>\n</conversation>\n";
        assert!(judge::prompt(&i).contains(want), "{}", judge::prompt(&i));
    }

    #[test]
    fn judge_input_for_a_first_round_has_no_conversation() {
        let c = &parse_cases(ONE).unwrap()[0];
        let i = judge_input(c, "r", None);
        assert!(i.conversation.is_empty());
        assert!(!judge::prompt(&i).contains("<conversation>"), "{}", judge::prompt(&i));
    }

    /// The round trip for the earlier rounds: a stand-in judge, given a rubric
    /// that points at the conversation, passes a prompt for the API the user
    /// picked in it and fails one for the other.
    #[test]
    fn a_stand_in_judge_reads_the_users_earlier_answer() {
        let dir = scratch("judge-rounds");
        let root = &dir.0;
        let fake = root.join("fake-claude");
        let script = "#!/bin/sh\nwhile [ \"$1\" != --system-prompt-file ]; do shift; done\n\
            grep -q 'in the <conversation> section' \"$2\" || exit 3\n\
            p=$(cat); a=$(printf '%s' \"$p\" | sed -n 's/^<turn role=\"user\">\\(.*\\)<\\/turn>$/\\1/p')\n\
            [ -n \"$a\" ] || exit 4\n\
            case \"$p\" in *\"<reply>\"*\"$a\"*) echo 'CRITIQUE: uses the answer'; echo 'VERDICT: PASS';;\n\
            *) echo 'CRITIQUE: ignores the answer'; echo 'VERDICT: FAIL';; esac\n";
        stand_in(&fake, script);
        let c = &parse_cases(ANSWERED).unwrap()[0];
        let inputs = ["<prompt>cache the billing API</prompt>", "<prompt>cache the gateway</prompt>"].map(|r| judge_input(c, r, None));
        let got = judge::judge_all(&fake.display().to_string(), "haiku", &inputs, 1, root);
        let got: Vec<(bool, String)> = got.into_iter().map(|j| j.verdict.map(|v| (v.pass, v.critique)).unwrap()).collect();
        assert_eq!(got, [(true, "uses the answer".into()), (false, "ignores the answer".into())]);
    }

    #[test]
    fn judge_input_carries_the_case_window_and_output_type() {
        let c = &parse_cases(ONE).unwrap()[0];
        let i = judge_input(c, "<prompt>x</prompt>", None);
        assert_eq!(i.window, format!("{} · {} · {}", c.name, c.cmd, c.path));
        assert_eq!((i.out.as_str(), i.request.as_str()), (out_name(c.out), c.request.as_str()));
        assert_eq!(i.reply, "<prompt>x</prompt>");
    }

    #[test]
    fn the_checked_in_labels_read_as_118_rows_20_of_them_fails() {
        let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("evals/panel/owner-labels.jsonl");
        let l = judge::read_labels("owner-labels", &std::fs::read_to_string(p).unwrap()).unwrap();
        assert_eq!((l.len(), l.iter().filter(|l| !l.pass).count()), (118, 20));
    }

    /// Each field where a label's input is not its case's as `judge_input`
    /// builds it, as (key, field): window, out, screen, repo, request and
    /// conversation. An
    /// empty field is compared too, so a label that gained a screen or repo its
    /// case lacks is named. A label whose case is in neither list is not
    /// compared.
    fn label_drift(cases: &[Case], labels: &[judge::Label]) -> Vec<(String, &'static str)> {
        let mut out = vec![];
        for l in labels {
            let Some(c) = cases.iter().find(|c| c.id == l.case) else {
                continue;
            };
            let (want, got) = (judge_input(c, "", None), &l.input);
            for (f, w, g) in [
                ("window", &want.window, &got.window),
                ("out", &want.out, &got.out),
                ("screen", &want.screen, &got.screen),
                ("repo", &want.repo, &got.repo),
                ("request", &want.request, &got.request),
            ] {
                if w != g {
                    out.push((l.key.clone(), f));
                }
            }
            if want.conversation != got.conversation {
                out.push((l.key.clone(), "conversation"));
            }
        }
        out
    }

    /// One label row on `case` carrying ONE's crash case's input as the rig
    /// builds it (window "bash · bash · /home/u", out "auto", screen
    /// "$ net-proxy\nboom", request "fix this", no repo), each `set` field
    /// replaced.
    fn crash_label(case: &str, set: &[(&str, &str)]) -> judge::Label {
        let i = judge_input(&parse_cases(ONE).unwrap()[0], "r", None);
        let mut j = serde_json::json!({"key": "k", "case": case, "verdict": "pass", "reply": "r",
            "window": i.window, "out": i.out, "screen": i.screen, "repo": i.repo,
            "request": i.request});
        for (k, v) in set {
            j[*k] = (*v).into();
        }
        judge::read_labels("t", &j.to_string()).unwrap().remove(0)
    }

    #[test]
    fn label_drift_names_each_field_that_differs_from_the_case() {
        let cases = parse_cases(ONE).unwrap();
        let rows: [(&str, judge::Label, &[&str]); 8] = [
            ("same", crash_label("crash", &[]), &[]),
            ("lost a # line", crash_label("crash", &[("screen", "$ net-proxy")]), &["screen"]),
            ("request", crash_label("crash", &[("request", "fix it")]), &["request"]),
            ("repo the case lacks", crash_label("crash", &[("repo", "x")]), &["repo"]),
            ("window", crash_label("crash", &[("window", "zsh · zsh · /home/u")]), &["window"]),
            ("out", crash_label("crash", &[("out", "text")]), &["out"]),
            (
                "all empty",
                crash_label("crash", &[("window", ""), ("out", ""), ("screen", ""), ("request", "")]),
                &["window", "out", "screen", "request"],
            ),
            ("no such case", crash_label("gone", &[("screen", "")]), &[]),
        ];
        for (name, l, want) in rows {
            let got: Vec<&str> = label_drift(&cases, &[l]).into_iter().map(|(_, f)| f).collect();
            assert_eq!(got, want, "{name}");
        }
        assert_eq!(label_drift(&cases, &[]), vec![]);
    }

    /// A label row on case `c` with `c`'s input as the rig builds it and the
    /// turns in `conversation` (a json list, or null for none).
    fn label_on(c: &Case, conversation: serde_json::Value) -> judge::Label {
        let i = judge_input(c, "r", None);
        let j = serde_json::json!({"key": "k", "case": c.id, "verdict": "pass", "reply": "r",
            "window": i.window, "out": i.out, "screen": i.screen, "repo": i.repo,
            "request": i.request, "conversation": conversation});
        judge::read_labels("t", &j.to_string()).unwrap().remove(0)
    }

    #[test]
    fn label_drift_names_a_conversation_that_differs_from_the_case() {
        let mut cases = parse_cases(ONE).unwrap();
        cases.extend(parse_cases(ANSWERED).unwrap());
        let (crash, cache) = (&cases[0], &cases[1]);
        let turns = serde_json::json!([{"role": "assistant", "text": "Which API? Options: gateway | billing"},
            {"role": "user", "text": "billing"}]);
        let other = serde_json::json!([{"role": "assistant", "text": "Which API? Options: gateway | billing"},
            {"role": "user", "text": "gateway"}]);
        let rows: [(&str, judge::Label, &[&str]); 4] = [
            ("same", label_on(cache, turns.clone()), &[]),
            ("lost its rounds", label_on(cache, serde_json::Value::Null), &["conversation"]),
            ("another answer", label_on(cache, other), &["conversation"]),
            ("rounds the case lacks", label_on(crash, turns), &["conversation"]),
        ];
        for (name, l, want) in rows {
            let got: Vec<&str> = label_drift(&cases, &[l]).into_iter().map(|(_, f)| f).collect();
            assert_eq!(got, want, "{name}");
        }
    }

    /// The judge's calibration grades each owner label against the window,
    /// output type, screen, repo and request the row stores, so each must be
    /// its case's, read by the rig's own parser: a builder that took `#91 ...`
    /// for a comment once dropped review-which-pr's PR list.
    #[test]
    fn each_owner_label_carries_its_cases_input() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("evals/panel");
        let read = |f: &str| std::fs::read_to_string(root.join(f)).unwrap();
        let (c, b) = (root.join("cases.txt"), root.join("holdout-blind.txt"));
        let mut cases = load(&c, Some(&b)).unwrap().cases;
        cases.extend(parse_cases(&read("explore.txt")).unwrap());
        let labels = judge::read_labels("owner-labels", &read("owner-labels.jsonl")).unwrap();
        let unmatched = labels.iter().filter(|l| !cases.iter().any(|c| c.id == l.case)).count();
        assert_eq!(unmatched, 0, "every label's case is in a cases file or explore.txt");
        assert_eq!(label_drift(&cases, &labels), vec![]);
    }

    /// The round trip: judge_all hands a stand-in claude the rubric as its
    /// system prompt file and the case on stdin, and reads its verdict back.
    #[test]
    fn judge_all_reads_back_a_stand_in_verdict() {
        let dir = scratch("judge-trip");
        let root = &dir.0;
        let fake = root.join("fake-claude");
        let script = "#!/bin/sh\nwhile [ \"$1\" != --system-prompt-file ]; do shift; done\n\
            grep -q 'exactly 2 options' \"$2\" || exit 3\n\
            grep -q 'deploy it' && echo 'CRITIQUE: saw it' && echo 'VERDICT: FAIL'\n";
        stand_in(&fake, script);
        let i = judge::Input {
            request: "deploy it".into(),
            reply: "r".into(),
            ..Default::default()
        };
        let got = judge::judge_all(&fake.display().to_string(), "haiku", &[i], 1, root);
        let v = got[0].verdict.clone().unwrap();
        assert_eq!((v.pass, v.critique.as_str()), (false, "saw it"));
    }

    /// A fresh temp dir, removed when the guard drops, a panicking test included.
    fn scratch(name: &str) -> judge::Scratch {
        let d = std::env::temp_dir().join(format!("panel-eval-{name}.{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        judge::Scratch(d)
    }

    /// A test that panics holding a scratch dir still removes it (#757).
    #[test]
    fn a_scratch_dir_is_removed_when_its_test_panics() {
        let (mut dir, mut made) = (PathBuf::new(), false);
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let s = scratch("panics");
            dir = s.0.clone();
            made = dir.is_dir(); // an assert here would be caught as the panic
            panic!("a failed assert");
        }));
        assert!(r.is_err(), "the closure panicked");
        assert!(made, "scratch made {}", dir.display());
        assert!(dir.ends_with(format!("panel-eval-panics.{}", std::process::id())));
        assert!(!dir.exists(), "{} left behind", dir.display());
    }

    /// The argument a stand-in script is started with to prove it starts. No
    /// caller of a stand-in passes it.
    const PROBE: &str = "--stand-in-probe";

    /// How many busy starts [`stand_in`] sits through. A start forks a process
    /// and waits for it to reach its exec, so it cannot end before the kernel
    /// has scheduled a process made after the one holding the script open:
    /// the count waits on the scheduler and cannot be spun through. On a
    /// loaded box the most one stand-in needed was 15, and 32 with no yield
    /// between starts (#877).
    const STARTS: usize = 2000;

    /// Writes `script` to `path` as an executable.
    fn write_exe(path: &Path, script: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, script).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Starts `script` with [`PROBE`] until a start gets past ETXTBSY, at most
    /// `cap` times, calling `busy` with the count after each busy start.
    /// Returns the number of busy starts. Panics on any other start error, on
    /// a probe that does not exit 0, and on a script still busy at `cap`.
    fn start_until_free(script: &Path, cap: usize, mut busy: impl FnMut(usize)) -> usize {
        use std::process::{Command, Stdio};
        let name = script.display();
        let mut last = None;
        for n in 0..cap {
            let mut c = Command::new(script);
            c.arg(PROBE).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
            match c.status() {
                Ok(s) if s.success() => return n,
                Ok(s) => panic!("stand-in {name}: its probe start ended with {s}, not exit 0"),
                Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) => {
                    last = Some(e);
                    busy(n + 1);
                }
                Err(e) => panic!("stand-in {name}: its probe start failed: {e}"),
            }
        }
        let last = last.map_or("no start made".to_string(), |e| e.to_string());
        panic!("stand-in {name}: ETXTBSY on each of {cap} starts, the cap; the last said: {last}")
    }

    /// Writes the stand-in `script` at `path` and returns the path once the
    /// script starts (#877). A fork on another test's thread copies the
    /// handle this write has open into its child, which holds it until that
    /// child execs, and an exec of the script meanwhile fails with ETXTBSY.
    /// So the script gets a first line that exits 0 on [`PROBE`] before any
    /// line of its own runs, and is started with it until that start is free.
    /// On any other start that line leaves `$?` at 0, as no line would (#888).
    /// It is an `if` and not a `[ ... ] || exit 0`: a test that fails or
    /// cannot be read then goes on to the script, where its tests see it,
    /// and never ends a real start at exit 0 with no line of the script run.
    fn stand_in(path: &Path, script: &str) -> String {
        let Some(body) = script.strip_prefix("#!/bin/sh\n") else {
            panic!("stand-in {}: script does not open with a #!/bin/sh line", path.display())
        };
        let probe = format!("if [ \"$1\" = {PROBE} ]; then exit 0; fi");
        write_exe(path, &format!("#!/bin/sh\n{probe}\n{body}"));
        start_until_free(path, STARTS, |_| std::thread::yield_now());
        path.display().to_string()
    }

    /// What `f` panics with.
    fn panic_of<T>(f: impl FnOnce() -> T) -> String {
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
        *r.err().expect("it panics").downcast::<String>().unwrap()
    }

    /// #877: the probe start leaves no trace a test could count. The script's
    /// own first line would log a call.
    #[test]
    fn a_stand_ins_probe_start_runs_none_of_its_script() {
        let dir = scratch("probe-quiet");
        let log = dir.0.join("calls.log");
        let script = format!("#!/bin/sh\necho call >> '{}'\n", log.display());
        let f = stand_in(&dir.0.join("fake-claude"), &script);
        assert!(!log.exists(), "the probe start ran the script");
        let run = |arg: &str| std::process::Command::new(&f).arg(arg).status().unwrap().code();
        assert_eq!((run("--version"), run(PROBE)), (Some(0), Some(0)));
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "call\n");
    }

    /// #888: on a real start the probe line leaves `$?` at 0, so a script with
    /// no command of its own, or one that opens with a bare `exit`, exits 0
    /// as the same text does without the line.
    #[test]
    fn a_stand_ins_probe_line_leaves_a_real_start_at_exit_0() {
        let dir = scratch("probe-status");
        let code = |(i, script): (usize, &str)| {
            let f = stand_in(&dir.0.join(format!("fake-{i}")), script);
            std::process::Command::new(f).status().unwrap().code()
        };
        let scripts = ["#!/bin/sh\n", "#!/bin/sh\nexit\n"];
        let codes: Vec<_> = scripts.into_iter().enumerate().map(code).collect();
        assert_eq!(codes, [Some(0), Some(0)], "only the shebang, then a bare exit");
    }

    /// #888: a real start reaches the script's own lines with `$?` at 0 and
    /// its arguments whole: with none, with one a stand-in for claude gets,
    /// and with two that an unquoted `$1` in the probe line reads as a true
    /// test, ending the start before the script.
    #[test]
    fn a_stand_ins_real_start_runs_its_script_whatever_the_first_argument() {
        let dir = scratch("probe-args");
        let f = stand_in(&dir.0.join("fake-claude"), "#!/bin/sh\necho \"$?:$#:$1\"\nexit 7\n");
        for args in [vec![], vec!["-p"], vec!["x -o y"], vec!["! x"]] {
            let out = std::process::Command::new(&f).args(&args).output().unwrap();
            let got = (out.status.code(), String::from_utf8(out.stdout).unwrap());
            let said = format!("0:{}:{}\n", args.len(), args.first().unwrap_or(&""));
            assert_eq!(got, (Some(7), said), "{args:?}");
        }
    }

    /// #877: a script is refused unless the probe line can go under `#!/bin/sh`.
    #[test]
    fn a_stand_in_script_without_the_sh_line_is_refused() {
        let dir = scratch("probe-shebang");
        for script in ["", "echo hi\n", "#!/bin/sh", "#!/bin/bash\necho hi\n"] {
            let f = dir.0.join("fake-claude");
            let said = panic_of(|| stand_in(&f, script));
            let want = "script does not open with a #!/bin/sh line";
            assert_eq!(said, format!("stand-in {}: {want}", f.display()), "{script:?}");
            assert!(!f.exists(), "{script:?} was written");
        }
    }

    /// #877, the mechanism alone: a handle open for writing makes the start
    /// fail with ETXTBSY, and the script is started again until it is closed.
    /// A fork on another test's thread can copy the handle and hold it for
    /// some starts more, so the count has a floor and no ceiling.
    ///
    /// Kernel dependency (#888): this test and the cap test below need the
    /// kernel to refuse the start of a file open for writing. Linux dropped
    /// that refusal in 6.11 (2a010c412853, "fs: don't block i_writecount
    /// during exec") and put it back with the revert 3b832035387f, which is
    /// in 6.13 and in the stable releases 6.12.2 and 6.11.11. On 6.11 to
    /// 6.11.10, 6.12 and 6.12.1 no start is busy, so both tests go red while
    /// [`stand_in`] is still right. Neither skips there: 6.11 is past its
    /// end of life, 6.12.2 replaced 6.12 and 6.12.1, and a skip is a way to
    /// pass without a busy start.
    #[test]
    fn a_busy_stand_in_is_started_again_until_its_writer_lets_go() {
        let dir = scratch("probe-held");
        let f = PathBuf::from(stand_in(&dir.0.join("fake-claude"), "#!/bin/sh\n"));
        let free = start_until_free(&f, 1, |n| panic!("busy start {n} with no writer"));
        assert_eq!(free, 0, "one start is enough for a script nobody has open");
        for held in [1, 3] {
            let mut writer = Some(std::fs::OpenOptions::new().append(true).open(&f).unwrap());
            let let_go = |n| writer = writer.take().filter(|_| n < held);
            let busy = start_until_free(&f, STARTS, let_go);
            let hint = "does this kernel refuse to start a file open for writing? (#888)";
            assert!(busy >= held, "{busy} busy starts, the writer held on for {held}: {hint}");
        }
    }

    /// #877: a script still busy at the cap fails its test, naming the
    /// script, the count and the error. It never hands the script back.
    /// It needs a kernel that refuses the start, as the test above says.
    #[test]
    fn a_stand_in_still_busy_at_the_cap_panics_naming_it() {
        let dir = scratch("probe-cap");
        let f = PathBuf::from(stand_in(&dir.0.join("fake-claude"), "#!/bin/sh\n"));
        let _writer = std::fs::OpenOptions::new().append(true).open(&f).unwrap();
        for cap in [1, 4] {
            let mut busy = vec![];
            let said = panic_of(|| start_until_free(&f, cap, |n| busy.push(n)));
            let want = format!("ETXTBSY on each of {cap} starts, the cap; the last said: ");
            assert!(said.starts_with(&format!("stand-in {}: {want}", f.display())), "{said}");
            assert!(said.ends_with("(os error 26)"), "{said}");
            assert_eq!(busy, (1..=cap).collect::<Vec<_>>(), "{said}");
        }
        let said = panic_of(|| start_until_free(&f, 0, |_| ()));
        assert!(said.ends_with("0 starts, the cap; the last said: no start made"), "{said}");
    }

    /// #877: only ETXTBSY is waited out. A start that fails any other way
    /// fails the test at once with that error, after no second start.
    #[test]
    fn a_stand_in_that_cannot_start_is_not_started_again() {
        let dir = scratch("probe-other");
        let (missing, plain) = (dir.0.join("missing"), dir.0.join("no-exec-bit"));
        std::fs::write(&plain, "#!/bin/sh\n").unwrap();
        for (f, errno) in [(&missing, libc::ENOENT), (&plain, libc::EACCES)] {
            let mut busy = 0;
            let said = panic_of(|| start_until_free(f, 9, |_| busy += 1));
            let want = std::io::Error::from_raw_os_error(errno);
            let head = format!("stand-in {}: its probe start failed", f.display());
            assert_eq!((said, busy), (format!("{head}: {want}"), 0));
        }
    }

    /// #877: a script that starts and exits non-zero on the probe is not
    /// called busy. Its test fails with the exit status, after one start.
    #[test]
    fn a_stand_in_whose_probe_exits_non_zero_is_not_called_busy() {
        let dir = scratch("probe-exit");
        let f = dir.0.join("fake-claude");
        for (last, status) in [("exit 7", "exit status: 7"), ("false", "exit status: 1")] {
            let script = &format!("#!/bin/sh\n{last}\n");
            write_exe(&f, script);
            let mut starts = 0;
            // the write above can itself be held by a fork: count the starts that ran
            let said = panic_of(|| start_until_free(&f, STARTS, |_| starts += 1));
            let want = format!("its probe start ended with {status}, not exit 0");
            assert_eq!(said, format!("stand-in {}: {want}", f.display()), "after {starts} busy");
        }
    }

    /// Stops the forking threads of the #877 race test when it drops, a
    /// panic on the writing thread included.
    struct StopForks<'a>(&'a std::sync::atomic::AtomicBool);

    impl Drop for StopForks<'_> {
        fn drop(&mut self) {
            self.0.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// Forks a child and reaps it, again and again until `stop` is set: what
    /// each forking thread of the #877 race test runs. Returns how many
    /// children it started.
    fn fork_until(stop: &std::sync::atomic::AtomicBool) -> usize {
        let mut forks = 0;
        while !stop.load(std::sync::atomic::Ordering::Relaxed) {
            forks += usize::from(std::process::Command::new("true").status().is_ok());
        }
        forks
    }

    /// #877, the race itself: threads fork in a loop, as the rig's tests do
    /// to each other, while this one writes a stand-in and starts it at once.
    /// Written with a plain `fs::write`, some of these starts fail with
    /// "Text file busy (os error 26)". Each thread must have forked, or the
    /// starts raced nothing (#888).
    #[test]
    fn a_stand_in_starts_at_once_while_other_threads_fork() {
        let dir = scratch("probe-race");
        let stop = std::sync::atomic::AtomicBool::new(false);
        let start = |i| {
            let f = stand_in(&dir.0.join(format!("fake-{i}")), "#!/bin/sh\n");
            std::process::Command::new(f).status().err().map(|e| format!("start {i}: {e}"))
        };
        let (failed, forks): (Vec<String>, Vec<usize>) = std::thread::scope(|s| {
            let stopper = StopForks(&stop);
            let forkers: Vec<_> = (0..FORKERS).map(|_| s.spawn(|| fork_until(&stop))).collect();
            let failed = (0..RACE_STARTS).filter_map(start).collect();
            drop(stopper);
            (failed, forkers.into_iter().map(|f| f.join().unwrap()).collect())
        });
        assert_eq!(failed, [] as [String; 0]);
        assert!(forks.iter().all(|n| *n > 0), "a thread forked nothing: {forks:?}");
    }

    /// The threads forking against the #877 race test's writer.
    const FORKERS: usize = 4;

    /// The stand-ins the #877 race test writes and starts.
    const RACE_STARTS: usize = 300;

    fn base_call(dir: &Path) -> Call {
        let timeout = Duration::from_secs(30);
        Call {
            claude: "claude".into(),
            timeout,
            dir: Some(dir.into()),
            effort: Effort::Medium,
        }
    }

    /// #598: each hermetic call gets an empty folder of its own; a plain one the panel's.
    #[test]
    fn a_hermetic_call_runs_in_a_fresh_folder_of_its_own() {
        let dir = scratch("cwds");
        let root = &dir.0;
        let base = base_call(Path::new("/panel/cache"));
        let a = call_in(&base, Some(root), 0, 0).unwrap().dir.unwrap();
        let b = call_in(&base, Some(root), 0, 1).unwrap().dir.unwrap();
        assert_ne!(a, b);
        assert!(a.starts_with(root) && b.starts_with(root));
        assert_eq!(std::fs::read_dir(&a).unwrap().count(), 0, "a fresh folder is empty");
        let again = call_in(&base, Some(root), 0, 0).unwrap_err();
        assert!(again.contains("case0-run0"), "never reused: {again}");
        assert_eq!(call_in(&base, None, 0, 0).unwrap().dir, base.dir);
    }

    /// The round trip: the panel's own Request, run on a hermetic call, starts
    /// claude in that call's folder (a stand-in claude that prints its cwd).
    #[test]
    fn the_panels_request_runs_claude_in_the_hermetic_folder() {
        let dir = scratch("cwd-trip");
        let root = &dir.0;
        let fake = root.join("fake-claude");
        stand_in(&fake, "#!/bin/sh\ncat >/dev/null\npwd -P\n");
        let base = Call {
            claude: fake.display().to_string(),
            ..base_call(root)
        };
        let call = call_in(&base, Some(root), 3, 1).unwrap();
        let mut req = Request::spawn_with(&call, &Profile::TEXT, "sys", "hi", "sonnet");
        let got = loop {
            match req.poll() {
                Some(a) => break a,
                None => std::thread::yield_now(),
            }
        };
        let want = std::fs::canonicalize(root.join("case3-run1")).unwrap();
        assert_eq!(got.unwrap().trim(), want.display().to_string());
    }

    #[test]
    fn only_a_1_makes_the_wrapped_call_hermetic() {
        let rows = [
            ("set to 1", Some("1"), true),
            ("unset", None, false),
            ("set to 0", Some("0"), false),
            ("empty", Some(""), false),
        ];
        for (name, var, want) in rows {
            assert_eq!(hermetic_wanted(var.map(OsString::from)), want, "{name}");
        }
    }

    /// #598 review: what main sets is what the wrapped call reads. The only test
    /// that touches AS_CLAUDE and HERMETIC in this process's environment.
    #[test]
    fn the_hand_off_reaches_the_wrapped_call() {
        let flag = |c: &std::process::Command| c.get_args().any(|a| a == HERMETIC_FLAGS[0]);
        for (hermetic, want) in [(true, true), (false, false), (true, true)] {
            // SAFETY: no other test reads or writes these variables
            assert_eq!(unsafe { hand_off("/bin/claude", hermetic) }, want);
            let real = as_claude(std::env::var_os(AS_CLAUDE), Some(OsStr::new("-p"))).unwrap();
            assert_eq!(real, "/bin/claude");
            let c = from_env(&real, [OsString::from("-p")]);
            assert_eq!(flag(&c), want, "hermetic {hermetic}");
        }
    }

    /// #598 review: a baseline from before the env field, compared with a hermetic run.
    #[test]
    fn compare_reads_each_rows_env_without_its_cwd_and_tells_them_apart() {
        let row =
            |id: &str, cwd: &str| format!(r#"{{"id":"{id}","pass":true,"env":{{"claude":"2.1.319","cwd":"{cwd}","hermetic":true}}}}"#);
        let herm = [row("a", "/t/cwd-7/case0-run0"), row("b", "/t/cwd-7/case1-run0")].join("\n");
        let rows = read_rows("H", &herm).unwrap();
        assert_eq!(rows[0].env.as_ref().unwrap()["cwd"], serde_json::Value::Null, "the cwd names a pid");
        assert_eq!(envs_of(&rows).len(), 1, "one environment for the whole run");
        let old = read_rows("O", "{\"id\":\"a\",\"pass\":true}\n").unwrap();
        assert_eq!(envs_of(&old), [None]);
        assert!(envs_differ(&old, &rows) && !envs_differ(&rows, &rows));
    }

    #[test]
    fn the_fingerprint_names_the_version_the_cwd_the_sources_and_the_vars() {
        let var = |k: &str| (k == "HOME").then(|| "/home/u".to_string());
        let f = fingerprint(
            "2.1.319 (Claude Code)",
            true,
            Some(Path::new("/t/cwd")),
            Some(Path::new("/c")),
            Effort::Low,
            var,
        );
        assert_eq!(
            (f.claude.as_str(), f.cwd.as_str()),
            ("2.1.319 (Claude Code)", "/t/cwd/<case>-<run>")
        );
        assert_eq!((f.hermetic, f.setting_sources.as_deref()), (true, Some("")));
        assert_eq!(f.vars[0], ("HOME", Some("/home/u".into())));
        assert_eq!(f.vars[3], ("CLAUDE_CONFIG_DIR", None));
        let plain = fingerprint("v", false, None, Some(Path::new("/c")), Effort::Medium, var);
        assert_eq!((plain.hermetic, plain.cwd.as_str()), (false, "/c"));
        assert_eq!(fingerprint("v", false, None, None, Effort::Medium, var).cwd, "(no cache folder)");
        assert_eq!(f.json()["vars"]["XDG_CONFIG_HOME"], serde_json::Value::Null);
        // an unset name is in the row as null, not left out of it (#875)
        assert!(f.json()["vars"].as_object().unwrap().contains_key("XDG_CONFIG_HOME"));
    }

    /// #623: the panel's own call loads no setting source, so a plain run does not either.
    #[test]
    fn a_plain_run_loads_the_setting_sources_the_panel_does() {
        let plain = fingerprint("v", false, None, Some(Path::new("/c")), Effort::Medium, |_: &str| None::<String>);
        assert_eq!(plain.setting_sources.as_deref(), Some(""));
    }

    /// #853: the fingerprint names the panel call's three variables as the calls
    /// get them: the rig's own value when it has one, else the panel's. A
    /// value set to nothing is one the rig has (#859): the calls get it empty.
    #[test]
    fn the_fingerprint_names_the_call_env_as_the_calls_get_it() {
        let var = |k: &str| match k {
            "DISABLE_TELEMETRY" => Some("0".to_string()),
            "DISABLE_AUTOUPDATER" => Some(String::new()),
            _ => None,
        };
        let f = fingerprint("v", true, None, Some(Path::new("/c")), Effort::Medium, var);
        let names = ["DISABLE_TELEMETRY", "DISABLE_AUTOUPDATER", "DISABLE_ERROR_REPORTING"];
        let got = names.map(|k| f.json()["vars"][k].clone());
        assert_eq!(got, ["0", "", "1"].map(serde_json::Value::from));
    }

    /// The fingerprint's record of `k` when the rig's env holds it as `bytes`.
    fn recorded(k: &str, bytes: Option<&[u8]>) -> serde_json::Value {
        use std::os::unix::ffi::OsStringExt;
        let var = |n: &str| bytes.filter(|_| n == k).map(|b| OsString::from_vec(b.to_vec()));
        fingerprint("v", true, None, Some(Path::new("/c")), Effort::Medium, var).json()["vars"][k].clone()
    }

    /// #871: the spawn passes on a value that is not UTF-8, so the fingerprint
    /// records it as set: not as the unset variable's `null`, nor the panel's `1`.
    #[test]
    fn a_value_that_is_not_utf8_is_recorded_as_set_with_its_bytes() {
        for k in ["HOME", "DISABLE_TELEMETRY"] {
            let got = recorded(k, Some(b"\xff"));
            assert_ne!(got, recorded(k, None), "{k}: as unset");
            assert_eq!(got, serde_json::json!({ "bytes": "ff" }), "{k}");
        }
        // two hex digits for a byte under 16 too, in the value's own order (#875)
        assert_eq!(recorded("HOME", Some(b"\xff\x01")), serde_json::json!({ "bytes": "ff01" }));
    }

    /// #871: nor is it the empty value, which stays the string it was (#859).
    #[test]
    fn a_value_that_is_not_utf8_is_not_recorded_as_the_empty_one() {
        for k in ["HOME", "DISABLE_TELEMETRY"] {
            let empty = recorded(k, Some(b""));
            assert_eq!(empty, "", "{k}");
            assert_ne!(recorded(k, Some(b"\xff")), empty, "{k}");
        }
    }

    /// #871: two values that are not UTF-8 are recorded apart, byte by byte.
    #[test]
    fn two_values_that_are_not_utf8_are_recorded_apart() {
        let pairs: [(&str, &[u8], &[u8]); 5] = [
            ("another byte", b"\xff", b"\xfe"),
            ("its text part", b"a\xff", b"b\xff"),
            ("one more byte", b"\xff", b"\xff\xff"),
            ("where a byte ends", b"\xff\x01\x23", b"\xff\x12\x03"),
            ("their order", b"\xff\xfe", b"\xfe\xff"),
        ];
        for (row, a, b) in pairs {
            assert_ne!(recorded("HOME", Some(a)), recorded("HOME", Some(b)), "{row}");
        }
    }

    /// #871: no text is recorded as bytes are: not the lossy reading, with
    /// U+FFFD for the bad byte, nor text spelling the hex or the summary's words.
    #[test]
    fn a_value_that_is_not_utf8_is_recorded_apart_from_every_text() {
        let got = recorded("HOME", Some(b"\xff"));
        let line = Var::Bytes(vec![0xff]).to_string();
        for text in ["\u{fffd}", "ff", r#"{"bytes":"ff"}"#, line.as_str()] {
            assert_ne!(got, recorded("HOME", Some(text.as_bytes())), "{text}");
            assert_eq!(recorded("HOME", Some(text.as_bytes())), text);
        }
    }

    /// A text value is recorded whole (#875): the spaces at its ends, its
    /// capitals, and every character of a long one.
    #[test]
    fn a_text_value_is_recorded_byte_for_byte() {
        let long = "/Made-Up/".repeat(40);
        for text in [" A ", "\tb\n", long.as_str()] {
            assert_eq!(recorded("HOME", Some(text.as_bytes())), text, "{text:?}");
        }
    }

    /// The summary's environment line for a fingerprint whose one variable is `v`.
    fn env_line(v: Option<Var>) -> String {
        let mut f = fingerprint("v", true, None, Some(Path::new("/c")), Effort::Medium, |_: &str| None::<String>);
        f.vars = vec![("HOME", v)];
        f.to_string()
    }

    /// #871: the summary's environment line tells the three apart as the rows do.
    #[test]
    fn the_environment_line_tells_not_utf8_from_unset_and_from_empty() {
        let bytes = |b: &[u8]| env_line(Some(Var::Bytes(b.to_vec())));
        assert_ne!(bytes(b"\xff"), env_line(None), "as unset");
        assert_ne!(bytes(b"\xff"), env_line(Some("".into())), "as empty");
        assert_ne!(bytes(b"\xff"), bytes(b"\xfe"), "as another byte");
        // its words, and the whole value two hex digits a byte (#875)
        let line = bytes(b"\xff\x01");
        assert!(line.ends_with("; HOME=(not UTF-8, bytes ff01)"), "{line}");
    }

    /// The line still names a text value as it is, an empty one as nothing
    /// and an unset one in words, so the last two read apart (#875).
    #[test]
    fn the_environment_line_names_a_text_value_as_it_is_and_an_unset_one() {
        let long = "/Made-Up/".repeat(40);
        for text in [" /Home/u v ", "", long.as_str()] {
            let line = env_line(Some(text.into()));
            assert!(line.ends_with(&format!("; HOME={text}")), "{line:?}");
        }
        let unset = env_line(None);
        assert!(unset.ends_with("; HOME=(unset)"), "{unset}");
    }

    /// The effort the calls get, from COCKPIT_PANEL_EFFORT, is in the fingerprint.
    #[test]
    fn the_fingerprint_names_the_effort() {
        let f = fingerprint("v", true, None, Some(Path::new("/c")), Effort::XHigh, |_: &str| None::<String>);
        assert_eq!(f.json()["effort"], "xhigh");
    }

    #[test]
    fn the_variable_is_honoured_only_for_the_call_argv() {
        let real = || Some(OsString::from("/bin/claude"));
        assert_eq!(as_claude(real(), Some(OsStr::new("-p"))), real());
        assert_eq!(as_claude(real(), Some(OsStr::new("--check"))), None);
        assert_eq!(as_claude(real(), Some(OsStr::new("--compare"))), None);
        assert_eq!(as_claude(real(), None), None);
        assert_eq!(as_claude(None, Some(OsStr::new("-p"))), None);
    }

    #[test]
    fn paired_pass_all_counts_only_cases_both_sides_graded_in_full() {
        let c = |id: &str, a, b| Cmp {
            id: id.into(),
            expect: "ask".into(),
            a,
            b,
        };
        let cmp = [
            c("x", Some((3, 3, 0)), Some((2, 3, 0))),
            c("w", Some((3, 3, 0)), Some((3, 3, 0))),
            c("only-a", Some((3, 3, 0)), None),
            c("err-b", Some((0, 3, 0)), Some((2, 2, 1))),
        ];
        assert_eq!(paired_pass_all(&cmp), (Of(2, 2), Of(1, 2)));
        assert_eq!(paired_pass_all(&[]), (Of(0, 0), Of(0, 0)));
    }

    /// A made-up held-out case: ONE renamed, with `holdout: yes`.
    fn held(id: &str) -> String {
        let c = ONE.replace("# a comment\n", "").replace("=== crash", &format!("=== {id}"));
        c.replace("expect: write", "expect: write\nholdout: yes")
    }

    /// A scratch dir holding a cases file and a held-out file, with their paths.
    fn two_files(name: &str, cases: &str, blind: &str) -> (judge::Scratch, PathBuf, PathBuf) {
        let d = scratch(name);
        let (c, b) = (d.0.join("cases.txt"), d.0.join("holdout-blind.txt"));
        std::fs::write(&c, cases).unwrap();
        std::fs::write(&b, blind).unwrap();
        (d, c, b)
    }

    /// #783: the held-out file loads beside cases.txt; `--cases` loads only its path.
    #[test]
    fn the_held_out_file_loads_unless_cases_names_a_file() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("evals/panel");
        let o = opts(args("")).unwrap();
        assert_eq!(o.cases, root.join("cases.txt"));
        assert_eq!(o.blind, Some(root.join("holdout-blind.txt")));
        let (_d, c, _) = two_files("explicit", ONE, &held("blind-a"));
        let o = opts(vec!["--cases".into(), c.display().to_string()]).unwrap();
        assert_eq!(o.blind, None);
        assert_eq!(run_cases(&o).unwrap().from, [(c, 1)]);
    }

    /// #783: a plain run, `--check` included, reads both shipped files.
    #[test]
    fn a_plain_run_reads_the_held_out_file() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("evals/panel");
        let from = run_cases(&opts(args("--check")).unwrap()).unwrap().from;
        let paths: Vec<&PathBuf> = from.iter().map(|(p, _)| p).collect();
        assert_eq!(paths, [&root.join("cases.txt"), &root.join("holdout-blind.txt")]);
    }

    /// #783: `--overlap` keeps the held-out file; only `--cases` drops it.
    #[test]
    fn overlap_keeps_the_held_out_file() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("evals/panel");
        let o = opts(args("--overlap --from a --to b")).unwrap();
        assert_eq!(o.blind, Some(root.join("holdout-blind.txt")));
    }

    /// #783: the `--check` line names each file read, with its count.
    #[test]
    fn the_check_line_names_each_file_with_its_count() {
        let (_d, c, b) = two_files("line", ONE, &format!("{}{}", held("b1"), held("b2")));
        let Loaded { cases, from } = load(&c, Some(&b)).unwrap();
        let want = format!("from {} (1), {} (2)", c.display(), b.display());
        assert!(check_line(&cases, &from).ends_with(&want), "{}", check_line(&cases, &from));
    }

    /// #783: `--check` counts each file: the cases read from each, in order.
    #[test]
    fn check_counts_both_files() {
        let blind = format!("# readers\n{}{}", held("b1"), held("b2"));
        let (_d, c, b) = two_files("counts", ONE, &blind);
        let got = load(&c, Some(&b)).unwrap();
        assert_eq!(got.from, [(c, 1), (b, 2)]);
        assert_eq!(got.cases.len(), 3);
    }

    /// #783: a plain run counts a case from the held-out file as held out.
    #[test]
    fn a_held_out_file_case_counts_as_held_out_in_a_plain_run() {
        let (_d, c, b) = two_files("grouped", ONE, &held("b1"));
        let cases = load(&c, Some(&b)).unwrap().cases;
        let pass = || {
            Some(Grade {
                pass: true,
                ..Grade::default()
            })
        };
        let at = |id: &str| cases.iter().position(|c| c.id == id).unwrap();
        let t = tally(&cases, &[(at("crash"), 1, pass()), (at("b1"), 1, pass())]);
        assert_eq!((t.passed, t.holdout), (Of(2, 2), Of(1, 1)));
    }

    /// #783: every case in the held-out file says `holdout: yes`.
    #[test]
    fn a_held_out_file_case_without_holdout_yes_fails() {
        let rows = [
            ("no key", held("b1").replace("holdout: yes\n", "")),
            ("no", held("b1").replace(": yes", ": no")),
            // #872: a body line is not the key, here as in a loud file
            ("a body line only", held("b1").replace("holdout: yes\n", "").replace("boom\n", BODY)),
        ];
        for (row, blind) in rows {
            let (_d, c, b) = two_files(&format!("nokey-{}", row.replace(' ', "-")), ONE, &blind);
            let e = load(&c, Some(&b)).err().unwrap_or_else(|| panic!("{row}: loaded"));
            let want = "line 1: every case in this file needs holdout: yes";
            assert_eq!(e, format!("{}: {want}", b.display()), "{row}");
        }
    }

    /// #834: a whole case quoted inside a held-out request opens a case of
    /// held text with no `holdout` key: it is refused at its `===` line, and
    /// the error names neither its id nor its lines.
    #[test]
    fn a_case_quoted_in_a_held_out_request_is_refused_unshown() {
        let quoted = "=== made-up-inner\nkind: bug\nwindow: bash · bash · /home/u\nexpect: write\n\
                      --- request\nMADE-UP quoted request\n";
        let inner = held("b1").replace("fix this\n", &format!("fix this\n{quoted}"));
        let blind = format!("# readers\n{inner}");
        let (_d, c, b) = two_files("quoted", ONE, &blind);
        let e = load(&c, Some(&b)).err().expect("a quoted case loaded");
        let want = "line 13: every case in this file needs holdout: yes";
        assert_eq!(e, format!("{}: {want}", b.display()));
    }

    /// Each row: a parse error in the second of two made-up held-out cases, as
    /// the line it is on, the rule it breaks, and the text replaced to break it.
    fn quiet_rows() -> [(usize, &'static str, &'static str, &'static str); 9] {
        let req = "--- request\n";
        [
            (16, "not key: value", "kind: bug\n", "kind: bug\nMADE-UP stray line\n"),
            (18, "holdout is yes or no", "holdout: yes", "holdout: maybe"),
            (14, "no expect", "expect: write\n", ""),
            (16, "unknown key", "kind: bug\n", "kind: bug\nMADE-UP-KEY: x\n"),
            (16, "unknown out", "kind: bug\n", "kind: bug\nout: MADE-UP\n"),
            (23, "unknown section", req, "--- MADE-UP\n--- request\n"),
            (
                23,
                "conversation is user: and assistant: lines",
                req,
                "--- conversation\nMADE-UP\n--- request\n",
            ),
            (
                23,
                "refs are path, path:a or path:a-b lines",
                req,
                "--- refs\nMADE-UP:x-y\n--- request\n",
            ),
            (
                23,
                "changes are sha, PR #N, issue #N or CI run N lines with a title, or one in: line",
                req,
                "--- changes\nMADE-UP\n--- request\n",
            ),
        ]
    }

    /// Two made-up held-out cases under a header, the second, b1, with `from`
    /// replaced by `to`.
    fn quiet_text(from: &str, to: &str) -> String {
        format!("# readers\n#\n{}{}", held("b0"), held("b1").replace(from, to))
    }

    /// #783: a held-out file's parse error gives the line and the rule broken,
    /// never the line's text; a rule of the whole case gives its `===` line.
    /// The bad line sits in the file's second case.
    #[test]
    fn a_held_out_file_error_never_shows_the_files_text() {
        for (i, (line, rule, from, to)) in quiet_rows().into_iter().enumerate() {
            let (_d, c, b) = two_files(&format!("quiet-{i}"), ONE, &quiet_text(from, to));
            let e = load(&c, Some(&b)).err().unwrap_or_else(|| panic!("{rule}: loaded"));
            assert_eq!(e, format!("{}: case b1: line {line}: {rule}", b.display()));
        }
    }

    /// #797: a parse error in a `holdout: yes` case in cases.txt gives the line
    /// and the rule broken, never the line's text, as the held-out file does.
    #[test]
    fn a_held_out_case_error_in_the_cases_file_never_shows_its_text() {
        for (i, (line, rule, from, to)) in quiet_rows().into_iter().enumerate() {
            let (_d, c, b) = two_files(&format!("quiet-cases-{i}"), &quiet_text(from, to), "");
            let e = load(&c, Some(&b)).err().unwrap_or_else(|| panic!("{rule}: loaded"));
            assert_eq!(e, format!("{}: case b1: line {line}: {rule}", c.display()));
        }
    }

    /// #825: `text` with `lines` added to its last case's request.
    fn in_request(text: &str, lines: &str) -> String {
        text.replace("fix this\n", &format!("fix this\n{lines}"))
    }

    /// #825: in a loud file a `=== ` line whose rest is not a name opens no
    /// case: it stays in the request, held out or tune, and the count holds.
    /// A pytest banner in either shape stays too.
    #[test]
    fn a_case_line_that_is_not_a_name_is_request_text_in_the_cases_file() {
        let rows = [
            "=== RUN   MADE-UP\n    made_up_test.go:12: boom\n",
            "===== test session starts =====\nrootdir: /made/up\n",
            "=== test session starts ===\ncachedir: .made-up\n",
        ];
        for (i, line) in rows.into_iter().enumerate() {
            let tune = held("b1").replace("holdout: yes\n", "");
            for (mark, case) in [("held", held("b1")), ("tune", tune)] {
                let cases = format!("{ONE}{}", in_request(&case, line));
                // #861: with no cases file beside it, a held-out case loads only
                // from the held-out file, which `--cases` reads as it reads a
                // loud file, but without the refusal
                let (_d, c, b) = two_files(&format!("eq-req-{i}-{mark}"), &cases, &cases);
                let file = if mark == "held" { &b } else { &c };
                let got = load(file, None).unwrap_or_else(|e| panic!("{line:?} {mark}: {e}"));
                assert_eq!(got.from[0].1, 2, "{line:?} {mark}");
                let want = format!("fix this\n{}", line.trim_end());
                assert_eq!(got.cases[1].request, want, "{mark}");
            }
        }
    }

    /// #797: a held-out case's id in cases.txt must be a name, as in the
    /// held-out file, so an error cannot show case text as its id. A tune
    /// case's id in cases.txt may be any text.
    #[test]
    fn a_held_out_id_in_the_cases_file_that_is_not_a_name_is_refused_unshown() {
        let odd = held("b1").replace("=== b1", "=== MADE-UP secret id");
        let (_d, c, b) = two_files("quiet-id", &odd, "");
        let e = load(&c, Some(&b)).err().expect("a held-out id that is not a name loaded");
        let rule = "line 1: an id is lowercase letters, digits and -";
        assert_eq!(e, format!("{}: {rule}", c.display()));
        let tune = odd.replace("holdout: yes\n", "");
        let (_d, c, b) = two_files("loud-id", &tune, "");
        let got = load(&c, Some(&b)).unwrap_or_else(|e| panic!("tune: {e}"));
        assert_eq!(got.cases[0].id, "MADE-UP secret id");
    }

    /// #825 ruling: a mistyped case line, its id not a name, still opens a
    /// case when a known header key follows, so it never joins the case
    /// above. A held-out one, or one right after a held-out case, is refused
    /// unshown; a tune one loads, as before #825.
    #[test]
    fn a_mistyped_case_line_before_a_key_opens_a_case() {
        let tune = |id: &str| ONE.replace("# a comment\n", "").replace("=== crash", id);
        let typo = |id: &str| held("b1").replace("=== b1", id);
        let id_rule = "an id is lowercase letters, digits and -";
        // #835: a tune case quiet only through the held-out case above has no id rule
        let net = "the case above is held out, and this === line is not a case line";
        // #859: held out by a line of its screen only, so its `holdout` key is unset.
        // The guard refuses such a case (#872), but only once the file parses:
        // here the next case's `===` line is a parse error, which comes first
        let by_body = tune("=== b1").replace("boom\n", "boom\nholdout: yes\n");
        let rows = [
            ("tune, then held", format!("{ONE}{}", typo("=== MADE-UP-3")), 12, id_rule),
            ("held first", format!("{}{ONE}", typo("=== made_up_3")), 1, id_rule),
            ("held, then tune", format!("{}{}", held("b1"), tune("=== MADE-UP-3")), 12, net),
            ("body-held, then tune", format!("{by_body}{}", tune("=== MADE-UP-3")), 12, net),
            ("blank and # lines", format!("{ONE}{}", typo("=== MADE-UP-3\n\n# c\n")), 12, id_rule),
        ];
        for (i, (row, cases, line, rule)) in rows.into_iter().enumerate() {
            let (_d, c, b) = two_files(&format!("typo-{i}"), &cases, "");
            let e = load(&c, Some(&b)).err().unwrap_or_else(|| panic!("{row}: loaded"));
            assert_eq!(e, format!("{}: line {line}: {rule}", c.display()), "{row}");
        }
        let (_d, c, b) = two_files("typo-tune", &format!("{ONE}{}", tune("=== made_up_3")), "");
        let got = load(&c, Some(&b)).unwrap_or_else(|e| panic!("tune, then tune: {e}"));
        let ids: Vec<&str> = got.cases.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["crash", "made_up_3"]);
    }

    /// #825 review: a held-out case whose case line lacks its space opens no
    /// case and joins the case above. When that case ends in a refs or a
    /// conversation section, its error names the line and the rule only:
    /// the case is quiet when any line of it is a `holdout` key.
    #[test]
    fn a_held_out_case_joined_to_the_case_above_errs_unshown() {
        let rows = [
            ("refs", "refs are path, path:a or path:a-b lines"),
            ("conversation", "conversation is user: and assistant: lines"),
        ];
        let joined = held("made-up-3").replace("=== made-up-3", "===made-up-3");
        for (section, rule) in rows {
            let cases = format!("{ONE}--- {section}\n{joined}");
            let (_d, c, b) = two_files(&format!("joined-{section}"), &cases, "");
            let e = load(&c, Some(&b)).err().unwrap_or_else(|| panic!("{section}: loaded"));
            assert_eq!(e, format!("{}: case crash: line 12: {rule}", c.display()), "{section}");
        }
    }

    /// #835: a case with an id that is not a name, quiet only because a body
    /// line says `holdout: yes`, is refused at its `===` line with a message
    /// that does not cite the held-out id rule: the parser reads it as tune.
    /// Held out by its header, the same case gets the id rule's message.
    #[test]
    fn a_case_held_out_by_a_body_line_names_why_its_id_is_refused() {
        let typo = ONE.replace("=== crash", "=== MADE-UP-3");
        let by_body = "a body line holds this case out, and its === line is not a case line";
        let by_head = "an id is lowercase letters, digits and -";
        let rows = [
            ("body", typo.replace("boom\n", "boom\nholdout: yes\n"), by_body),
            ("header", typo.replace("expect: write\n", "expect: write\nholdout: yes\n"), by_head),
        ];
        for (row, cases, rule) in rows {
            let (_d, c, b) = two_files(&format!("body-id-{row}"), &cases, "");
            let e = load(&c, Some(&b)).err().unwrap_or_else(|| panic!("{row}: loaded"));
            assert_eq!(e, format!("{}: line 2: {rule}", c.display()), "{row}");
        }
    }

    /// #825 review: held-ness is read from every line of a case, bodies
    /// included, so a `holdout: yes` line in a tune case's screen makes its
    /// errors quiet too. It can only hide text; the case still parses as tune.
    /// With no bad line, cases.txt refuses it and the held-out file named by
    /// `--cases` loads it, its `holdout` key unset (#872).
    #[test]
    fn a_holdout_line_in_a_body_makes_the_case_quiet() {
        let tune = ONE.replace("boom\n", "boom\nholdout: yes\n");
        let bad = tune.replace("kind: bug\n", "kind: bug\nMADE-UP stray line\n");
        let (_d, c, b) = two_files("body-held", &bad, "");
        let e = load(&c, Some(&b)).err().expect("a bad line loaded");
        assert_eq!(e, format!("{}: case crash: line 4: not key: value", c.display()));
        let (_d, c, b) = two_files("body-held-ok", &tune, &tune);
        let e = load(&c, None).err().expect("a case a body line holds out loaded");
        assert_eq!(e, format!("{}: line 2: {GUARD}", c.display()));
        let got = load(&b, None).unwrap_or_else(|e| panic!("{e}"));
        assert!(!got.cases[0].holdout && got.cases[0].screen.ends_with("holdout: yes"));
    }

    /// #825 review: every key of KEYS has its own arm in parse_some, so a
    /// key added to the list alone panics here rather than being ignored.
    #[test]
    fn every_header_key_is_read() {
        let rows = [
            ("kind", "bug"),
            ("window", "bash · bash · /home/u"),
            ("out", "text"),
            ("out_is", "text"),
            ("expect", "write"),
            ("ask_any", "made-up"),
            ("must", "made-up"),
            ("must_not", "made-up"),
            ("holdout", "no"),
            ("explore", "invoicer"),
            ("note", "made-up"),
            ("flow", "explain"),
            ("lead", "made-up"),
            ("agent_prompt", "no"),
        ];
        assert_eq!(rows.map(|r| r.0), KEYS);
        for (k, v) in rows {
            let window = ("window", "bash · bash · /home/u");
            let mut head = vec![("kind", "bug"), window, ("expect", "either")];
            // an Explain key goes on an Explain case (#1405)
            if matches!(k, "lead" | "agent_prompt") {
                head.push(("flow", "explain"));
            }
            match head.iter_mut().find(|h| h.0 == k) {
                Some(h) => h.1 = v,
                None => head.push((k, v)),
            }
            let lines: String = head.iter().map(|(k, v)| format!("{k}: {v}\n")).collect();
            let case = format!("=== made-up\n{lines}--- request\nfix this\n");
            parse_cases(&case).unwrap_or_else(|e| panic!("{k}: {e}"));
        }
    }

    /// #825 ruling, the documented limit: a body line `=== x` directly
    /// followed by a known `key:` line opens a case, name or not.
    #[test]
    fn a_body_case_line_before_a_known_key_opens_a_case() {
        for (i, x) in ["note", "RUN MADE-UP"].into_iter().enumerate() {
            let cases = in_request(ONE, &format!("=== {x}\nexpect: write\n"));
            let (_d, c, b) = two_files(&format!("limit-{i}"), &cases, "");
            let e = load(&c, Some(&b)).err().unwrap_or_else(|| panic!("{x}: loaded"));
            assert_eq!(e, format!("{}: case {x}: no request", c.display()));
        }
    }

    /// #825: in the held-out file the same line is an error naming the line only.
    #[test]
    fn a_case_line_that_is_not_a_name_is_an_error_in_the_held_out_file() {
        let blind = in_request(&held("b1"), "=== RUN   MADE-UP\nx\n");
        let (_d, c, b) = two_files("eq-held", ONE, &blind);
        let e = load(&c, Some(&b)).err().expect("a non-name === line loaded");
        let rule = "line 12: an id is lowercase letters, digits and -";
        assert_eq!(e, format!("{}: {rule}", b.display()));
    }

    /// #825: a name-shaped `=== ` line in a held-out case's request in
    /// cases.txt still opens a case, but that case's error, though it has no
    /// `holdout` key, names neither its id nor its lines: they are held text.
    #[test]
    fn a_case_after_a_held_out_case_errs_unshown() {
        let inner = "=== made-up-name\nMADE-UP secret line\n";
        let cases = format!("{ONE}{}", in_request(&held("b1"), inner));
        let (_d, c, b) = two_files("eq-net", &cases, "");
        let e = load(&c, Some(&b)).err().expect("a held-out request's fragment loaded");
        assert_eq!(e, format!("{}: line 24: not key: value", c.display()));
    }

    /// #825: the same line in a tune case's request gives the error it gave
    /// before, the id and the line quoted.
    #[test]
    fn a_case_after_a_tune_case_errs_as_before() {
        let tune = held("b1").replace("holdout: yes\n", "");
        let inner = "=== made-up-name\nMADE-UP secret line\n";
        let cases = format!("{ONE}{}", in_request(&tune, inner));
        let (_d, c, b) = two_files("eq-net-tune", &cases, "");
        let e = load(&c, Some(&b)).err().expect("a tune request's fragment loaded");
        let want = "case made-up-name: not key: value: MADE-UP secret line";
        assert_eq!(e, format!("{}: {want}", c.display()));
    }

    /// #797: a case's quietness is known before its keys are read, so a bad
    /// line above its `holdout: yes` line is unshown too.
    #[test]
    fn a_bad_line_above_holdout_yes_in_the_cases_file_is_unshown() {
        let bad = held("b1").replace("=== b1\n", "=== b1\nMADE-UP stray line\n");
        let (_d, c, b) = two_files("quiet-above", &bad, "");
        let e = load(&c, Some(&b)).err().expect("a bad line loaded");
        assert_eq!(e, format!("{}: case b1: line 2: not key: value", c.display()));
    }

    /// #797: a tune case in cases.txt, with no `holdout` key or `holdout: no`,
    /// still quotes its bad line.
    #[test]
    fn a_tune_case_error_in_the_cases_file_quotes_the_line() {
        let stray = "kind: bug\nMADE-UP stray line\n";
        for (row, mark) in [("no key", ""), ("no", "holdout: no\n")] {
            let tune = held("b1").replace("holdout: yes\n", mark).replace("kind: bug\n", stray);
            let (_d, c, b) = two_files(&format!("loud-{}", row.len()), &tune, "");
            let e = load(&c, Some(&b)).err().unwrap_or_else(|| panic!("{row}: loaded"));
            let want = format!("{}: case b1: not key: value: MADE-UP stray line", c.display());
            assert_eq!(e, want, "{row}");
        }
    }

    /// #797: each quiet row that hides text in a held-out case shows it in
    /// the same case without `holdout: yes`.
    #[test]
    fn a_tune_case_keeps_the_text_the_quiet_rows_hide() {
        let rows = quiet_rows().into_iter().filter(|r| r.3.contains("MADE-UP"));
        for (i, (_, rule, from, to)) in rows.enumerate() {
            let tune = quiet_text(from, to).replace("holdout: yes\n", "");
            let (_d, c, b) = two_files(&format!("loud-rows-{i}"), &tune, "");
            let e = load(&c, Some(&b)).err().unwrap_or_else(|| panic!("{rule}: loaded"));
            assert!(e.contains("MADE-UP"), "{rule}: {e}");
        }
    }

    /// #783: in the held-out file an id is a name, so a body line opening with
    /// `=== ` (Go's `=== RUN`) cannot carry the case's text into an error.
    #[test]
    fn a_held_out_file_id_that_is_not_a_name_is_refused_unshown() {
        let tail = "--- screen\n$ net-proxy\nboom\n--- request\nfix this\n";
        let moved = "--- request\nfix this\n--- screen\nboom\n=== RUN   MADE-UP-SECRET-TestLeak\n";
        let (_d, c, b) = two_files("bad-id", ONE, &held("b1").replace(tail, moved));
        let e = load(&c, Some(&b)).err().expect("a screen line made a case");
        assert_eq!(e, format!("{}: line 11: an id is lowercase letters, digits and -", b.display()));
    }

    /// #783: a line before the first case is a comment or blank, so a case
    /// whose `===` line is mistyped is an error, never a case quietly lost.
    /// The held-out file's error leaves the line out; cases.txt's shows it.
    #[test]
    fn a_line_before_the_first_case_is_an_error() {
        let rule = "line 2: before the first case, a line is a comment or blank";
        // a mistyped first `=== id` line is caught by its own, nearer rule
        let eq = "line 2: a line that starts with = is a case's === line";
        let typo = format!("# h\n{}", held("b1").replace("=== b1", "===b1"));
        let stray = format!("# h\nMADE-UP-PREAMBLE\n{}", held("b1"));
        for (row, blind, want) in [("no space", typo, eq), ("stray", stray.clone(), rule)] {
            let (_d, c, b) = two_files(&format!("pre-{}", row.len()), ONE, &blind);
            let e = load(&c, Some(&b)).err().unwrap_or_else(|| panic!("{row}: loaded"));
            assert_eq!(e, format!("{}: {want}", b.display()), "{row}");
        }
        let (_d, c, b) = two_files("pre-cases", &stray, "");
        let e = load(&c, Some(&b)).err().expect("cases.txt: loaded");
        assert_eq!(e, format!("{}: {rule}: MADE-UP-PREAMBLE", c.display()));
    }

    /// #783: in the held-out file a line opening with `=` is a case's `=== id`
    /// line, so a mistyped one is an error giving the line only, never text
    /// merged into the case before it.
    #[test]
    fn a_mistyped_case_line_is_an_error() {
        let rule = "a line that starts with = is a case's === line";
        let screen = "--- screen\n$ net-proxy\nboom\n";
        // silent before: b2 has no request, so b3's text and request join b2
        let b2 = held("b2").replace("--- request\nfix this\n", "");
        let merged = format!("{b2}{}", held("b3").replace("=== b3", "===b3").replace(screen, ""));
        // already an error before, but "request given twice" on a later line
        let twice = format!("{}{}", held("b1"), held("b2").replace("=== b2", "===b2"));
        let rows = [(10, merged), (10, held("b1").replace("boom\n", "boom\n== x\n")), (12, twice)];
        for (i, (line, blind)) in rows.into_iter().enumerate() {
            let (_d, c, b) = two_files(&format!("eq-{i}"), ONE, &blind);
            let e = load(&c, Some(&b)).err().unwrap_or_else(|| panic!("row {i}: loaded"));
            assert_eq!(e, format!("{}: line {line}: {rule}", b.display()), "row {i}");
        }
    }

    /// #783: in cases.txt a line opening with `=` is screen text: a pytest
    /// banner is a real screen line, and a dropped tune case shows in the counts.
    #[test]
    fn a_banner_line_stays_screen_text_in_the_cases_file() {
        let banner = "===== test session starts =====";
        let cases = ONE.replace("boom\n", &format!("boom\n{banner}\n"));
        let (_d, c, b) = two_files("eq-cases", &cases, "");
        let cases = load(&c, Some(&b)).unwrap_or_else(|e| panic!("{e}")).cases;
        assert_eq!(cases[0].screen, format!("$ net-proxy\nboom\n{banner}"));
    }

    /// #783: a parse error starts with the file it is in, cases.txt or the held-out file.
    /// `holdout: maybe` counts as held out (#797), so cases.txt's error gives the line too.
    #[test]
    fn a_parse_error_names_its_file() {
        let bad = held("zz").replace("holdout: yes", "holdout: maybe");
        let rows = [
            ("cases", format!("{ONE}{bad}"), String::new()),
            ("held-out", ONE.into(), bad.clone()),
        ];
        for (row, cases, blind) in rows {
            let (_d, c, b) = two_files(&format!("names-{row}"), &cases, &blind);
            let e = load(&c, Some(&b)).err().unwrap_or_else(|| panic!("{row}: loaded"));
            let want = match row {
                "cases" => format!("{}: case zz: line 16: holdout is yes or no", c.display()),
                _ => format!("{}: case zz: line 5: holdout is yes or no", b.display()),
            };
            assert_eq!(e, want, "{row}");
        }
    }

    /// #783: an id in both files is an error naming the id and the other file.
    #[test]
    fn an_id_in_both_files_fails() {
        let tune = held("b1").replace("holdout: yes\n", "");
        let (_d, c, b) = two_files("clash", &format!("{ONE}{tune}"), &held("b1"));
        let e = load(&c, Some(&b)).err().expect("an id in both files loaded");
        let other = format!("already in {}", c.display());
        assert!(e.contains("case b1: ") && e.contains(&other), "{e}");
    }

    /// #804: the error for a held-out id inside another id, at its `===` line.
    fn nested(line: usize) -> String {
        format!("line {line}: a held-out id is inside another id: --only cannot pick it alone")
    }

    /// #804: a held-out id inside another held-out id is refused at the inner
    /// case's `===` line, in either order, and the error names no id.
    #[test]
    fn a_held_out_id_inside_another_held_out_id_is_refused_unshown() {
        let rows = [
            ("inner first", ["made-up-1", "made-up-10"], 2),
            ("inner last", ["made-up-10", "made-up-1"], 13),
        ];
        for (i, (row, [x, y], line)) in rows.into_iter().enumerate() {
            let blind = format!("# readers\n{}{}", held(x), held(y));
            let (_d, c, b) = two_files(&format!("nest-{i}"), ONE, &blind);
            let e = load(&c, Some(&b)).err().unwrap_or_else(|| panic!("{row}: loaded"));
            assert_eq!(e, format!("{}: {}", b.display(), nested(line)), "{row}");
        }
    }

    /// #804: a held-out id inside a cases.txt id is refused the same way.
    #[test]
    fn a_held_out_id_inside_a_tune_id_is_refused_unshown() {
        let tune = ONE.replace("=== crash", "=== xmade-up-1-tune");
        let blind = format!("# readers\n{}", held("made-up-1"));
        let (_d, c, b) = two_files("nest-tune", &tune, &blind);
        let e = load(&c, Some(&b)).err().expect("a held-out id inside a tune id loaded");
        assert_eq!(e, format!("{}: {}", b.display(), nested(2)));
    }

    /// #804: a held-out case in cases.txt, its id inside a tune id or a
    /// held-out one, meets the guard before the nested check (#861). `--cases`
    /// on the held-out file runs that check, and the error names that file and
    /// the case's line.
    #[test]
    fn a_held_out_id_in_the_cases_file_inside_another_id_is_refused_unshown() {
        let tune = ONE.replace("=== crash", "=== xmade-up-1-tune");
        let in_tune = format!("{tune}{}", held("made-up-1"));
        let in_held = format!("# c\n{}{}", held("made-up-1"), held("made-up-10"));
        // #861: cases.txt refuses a held-out case first, by its line
        let rows = [("inside a tune id", &in_tune, 12), ("inside a held-out id", &in_held, 2)];
        for (i, (row, cases, line)) in rows.into_iter().enumerate() {
            let (_d, c, b) = two_files(&format!("nest-cases-{i}"), cases, "");
            let e = load(&c, Some(&b)).err().unwrap_or_else(|| panic!("{row}: loaded"));
            assert_eq!(e, format!("{}: line {line}: {GUARD}", c.display()), "{row}");
        }
        // `--cases` on the held-out file reads it as it reads a loud file, but
        // without the refusal: the check runs there too
        let (_d, _, b) = two_files("nest-cases-named", ONE, &in_tune);
        let e = load(&b, None).err().expect("--cases on the held-out file loaded");
        assert_eq!(e, format!("{}: {}", b.display(), nested(12)));
    }

    /// #804: ids that do not sit inside one another load, a tune id inside a
    /// held-out id included: `--only` on the held-out id still picks one. A
    /// tune id inside a tune id loads too: the check reads held-out ids only.
    #[test]
    fn held_out_ids_that_do_not_nest_load() {
        let tune = |id: &str| ONE.replace("=== crash", &format!("=== {id}"));
        let rows = [
            ("apart", ONE.to_string(), 1),
            ("tune inside", tune("made-up"), 1),
            ("tune inside tune", tune("two") + &tune("two-x"), 2),
        ];
        for (i, (row, cases, n)) in rows.into_iter().enumerate() {
            let blind = held("made-up-01") + &held("made-up-02");
            let (_d, c, b) = two_files(&format!("apart-{i}"), &cases, &blind);
            let got = load(&c, Some(&b)).unwrap_or_else(|e| panic!("{row}: {e}"));
            assert_eq!(got.from, [(c, n), (b, 2)], "{row}");
        }
    }

    /// #826: the error for a held-out id equal to a kind, at its `===` line.
    fn a_kind(line: usize) -> String {
        format!("line {line}: a held-out id is a case's kind: --only cannot pick it alone")
    }

    /// #826: a made-up held-out case `id` of kind `kind`.
    fn held_kind(id: &str, kind: &str) -> String {
        held(id).replace("kind: bug", &format!("kind: {kind}"))
    }

    /// #826: a held-out id equal to a kind is refused at its `===` line, the
    /// kind a tune case's, a held-out case's or its own. In cases.txt the guard
    /// refuses the case first (#861); `--cases` on the held-out file, with no
    /// file beside it, runs the check. The error names no id or kind.
    #[test]
    fn a_held_out_id_equal_to_a_kind_is_refused_unshown() {
        let two_held = held_kind("made-up-k", "ops") + &held_kind("made-up-2", "made-up-k");
        let in_cases = format!("{ONE}{}", held_kind("bug", "ops"));
        let rows = [
            ("a tune kind", ONE.to_string(), held_kind("bug", "ops")),
            ("a held-out kind", ONE.to_string(), two_held),
            ("its own kind", ONE.to_string(), held_kind("ops", "ops")),
        ];
        for (i, (row, cases, blind)) in rows.into_iter().enumerate() {
            let (_d, c, b) = two_files(&format!("kind-{i}"), &cases, &blind);
            let e = load(&c, Some(&b)).err().unwrap_or_else(|| panic!("{row}: loaded"));
            assert_eq!(e, format!("{}: {}", b.display(), a_kind(1)), "{row}");
        }
        // #861: cases.txt refuses a held-out case first; `--cases` on the
        // held-out file reads it as it reads a loud file, but without the
        // refusal: the check runs there too
        let (_d, c, b) = two_files("kind-cases", &in_cases, &in_cases);
        let e = load(&c, Some(&b)).err().expect("a held-out case in cases.txt loaded");
        assert_eq!(e, format!("{}: line 12: {GUARD}", c.display()));
        let e = load(&b, None).err().expect("--cases on the held-out file loaded");
        assert_eq!(e, format!("{}: {}", b.display(), a_kind(12)));
    }

    /// #826: a tune id equal to a kind loads, and so do ids and kinds apart.
    #[test]
    fn ids_equal_to_no_held_out_kind_load() {
        let tune = |id: &str| ONE.replace("=== crash", &format!("=== {id}"));
        let rows = [("apart", ONE.to_string(), 1), ("a tune id is a kind", tune("bug") + ONE, 2)];
        for (i, (row, cases, n)) in rows.into_iter().enumerate() {
            let blind = held_kind("made-up-01", "ops");
            let (_d, c, b) = two_files(&format!("kind-apart-{i}"), &cases, &blind);
            let got = load(&c, Some(&b)).unwrap_or_else(|e| panic!("{row}: {e}"));
            assert_eq!(got.from, [(c, n), (b, 1)], "{row}");
        }
    }

    /// #861: the error for a held-out case in a loud file. It names the file
    /// the case belongs in, since the loud file may be of any name.
    const GUARD: &str = "a held-out case belongs in holdout-blind.txt";

    /// #861: ONE, then a made-up case whose `holdout:` line says `v`.
    fn marked(v: &str) -> String {
        format!("{ONE}{}", held("made-up-1").replace("holdout: yes", &format!("holdout: {v}")))
    }

    /// #861: a loud file refuses a `holdout: yes` case whatever its name:
    /// cases.txt, explore.txt, a `--cases` file whose name only ends as the
    /// held-out file's does. With or without the held-out file beside it, the
    /// error names the file, the case's `===` line and `holdout-blind.txt` as
    /// where the case belongs (#863), no id and no text.
    #[test]
    fn a_loud_file_refuses_a_held_out_case() {
        let (d, _, b) = two_files("loud-held-yes", "", "");
        for name in ["cases.txt", "explore.txt", "x-holdout-blind.txt"] {
            let p = d.0.join(name);
            std::fs::write(&p, marked("yes")).unwrap();
            for blind in [None, Some(b.as_path())] {
                let e = load(&p, blind).err().unwrap_or_else(|| panic!("{name}: loaded"));
                assert_eq!(e, format!("{}: line 12: {GUARD}", p.display()), "{name}");
            }
        }
    }

    /// #861: the held-out file's whole name is what `--cases` may read a
    /// held-out case from: in one dir the same text loads under that name and
    /// is refused under a name that only starts as it does.
    #[test]
    fn only_the_held_out_files_whole_name_loads_a_held_out_case() {
        let (d, _, b) = two_files("loud-held-name", "", &marked("yes"));
        let got = load(&b, None).unwrap_or_else(|e| panic!("the held-out file: {e}"));
        assert_eq!((got.from[0].1, got.cases[1].holdout), (2, true));
        let near = d.0.join("holdout-blind.txt.bak");
        std::fs::write(&near, marked("yes")).unwrap();
        let e = load(&near, None).err().expect("holdout-blind.txt.bak loaded");
        assert_eq!(e, format!("{}: line 12: {GUARD}", near.display()));
    }

    /// #861: a `holdout:` value that is neither `yes` nor `no` is refused too,
    /// while parsing: quietly, by the line it is on.
    #[test]
    fn a_loud_file_refuses_a_holdout_value_that_is_not_yes_or_no() {
        let (_d, c, b) = two_files("loud-held-maybe", &marked("maybe"), "");
        for blind in [None, Some(b.as_path())] {
            let e = load(&c, blind).err().expect("holdout: maybe loaded");
            let rule = "case made-up-1: line 16: holdout is yes or no";
            assert_eq!(e, format!("{}: {rule}", c.display()));
        }
    }

    /// #861: `holdout: no` loads from a loud file, as a tune case.
    #[test]
    fn a_loud_file_loads_a_case_marked_holdout_no() {
        let (_d, c, b) = two_files("loud-held-no", &marked("no"), "");
        let got = load(&c, Some(&b)).unwrap_or_else(|e| panic!("holdout: no: {e}"));
        assert_eq!((got.from[0].1, got.cases[1].holdout), (2, false));
    }

    /// #872: `boom`, the last line of ONE's screen, then a body line that
    /// holds the case out.
    const BODY: &str = "boom\nholdout: yes\n";

    /// #872: a made-up tune case, id `made-up-b`, with `line` as a line of its
    /// screen, its repo, its request or its refs. No header line of it says
    /// `holdout`.
    fn in_body(section: &str, line: &str) -> String {
        let c = ONE.replace("# a comment\n", "").replace("=== crash", "=== made-up-b");
        match section {
            "screen" => c.replace("boom\n", &format!("boom\n{line}\n")),
            "repo" => c.replace("--- request\n", &format!("--- repo\n{line}\n--- request\n")),
            "request" => c.replace("fix this\n", &format!("fix this\n{line}\n")),
            "refs" => c.replace("--- request\n", &format!("--- refs\n{line}\n--- request\n")),
            s => panic!("no section {s}"),
        }
    }

    /// #872: a loud file refuses a tune case that a body line holds out. A
    /// `holdout: yes` line of its screen, its repo or its request sets no
    /// `holdout` key, and the rig still reads the case as held (#825). So does
    /// a line of its refs, where a line that parses is a ref to a file named
    /// `holdout` (#873). With or without the held-out file beside it, the
    /// error is the guard's, at the case's `===` line: no id, no text, and not
    /// the body line's number.
    #[test]
    fn a_loud_file_refuses_a_case_a_body_line_holds_out() {
        let yes = "holdout: yes";
        let rows = [("screen", yes), ("repo", yes), ("request", yes), ("refs", "holdout:3")];
        for (section, line) in rows {
            let text = format!("{ONE}{}", in_body(section, line));
            let (_d, c, b) = two_files(&format!("body-guard-{section}"), &text, "");
            for blind in [None, Some(b.as_path())] {
                let e = load(&c, blind).err().unwrap_or_else(|| panic!("{section}: loaded"));
                assert_eq!(e, format!("{}: line 12: {GUARD}", c.display()), "{section}");
            }
        }
    }

    /// #872: `holdout: no` among a case's keys does not excuse a body line.
    /// A shipped tune case says `holdout: no`, so this is the shape one of
    /// them would have.
    #[test]
    fn a_holdout_no_key_does_not_excuse_a_body_line() {
        let no_key = "expect: write\nholdout: no";
        let keyed = in_body("request", "holdout: yes").replace("expect: write", no_key);
        let (_d, c, b) = two_files("body-guard-no-key", &format!("{ONE}{keyed}"), "");
        let e = load(&c, Some(&b)).err().expect("holdout: no with a body line loaded");
        assert_eq!(e, format!("{}: line 12: {GUARD}", c.display()));
    }

    /// #872: nor does a `holdout: no` line of a body excuse the case (#873).
    /// One line that holds the case out is enough, whatever the other
    /// `holdout` lines say, before it or after it, as a key or in a body.
    #[test]
    fn a_holdout_no_body_line_does_not_excuse_the_case() {
        let rows = [
            ("no, then yes, in a screen", in_body("screen", "holdout: no\nholdout: yes")),
            ("yes, then no, in a screen", in_body("screen", "holdout: yes\nholdout: no")),
            (
                "a yes key, no in the screen",
                held("made-up-b").replace("boom\n", "boom\nholdout: no\n"),
            ),
        ];
        for (i, (row, case)) in rows.into_iter().enumerate() {
            let text = format!("{ONE}{case}");
            let (_d, c, _) = two_files(&format!("body-guard-no-line-{i}"), &text, "");
            let e = load(&c, None).err().unwrap_or_else(|| panic!("{row}: loaded"));
            assert_eq!(e, format!("{}: line 12: {GUARD}", c.display()), "{row}");
        }
    }

    /// #873: a ref to lines of a file named `holdout` is a line the rule
    /// reads, so its case is refused: a false positive the rule accepts. The
    /// same file in a folder, or the whole file with no lines given, loads.
    #[test]
    fn a_ref_to_lines_of_a_file_named_holdout_holds_its_case_out() {
        let rows = [
            ("one line", "holdout:3", true),
            ("a range of lines", "holdout:3-9", true),
            ("in a folder", "dir/holdout:3", false),
            ("in the folder above", "../holdout:3", false),
            ("the whole file", "holdout", false),
        ];
        for (i, (row, line, refused)) in rows.into_iter().enumerate() {
            assert_eq!(held_head(line), refused, "{row}: the scan");
            let text = format!("{ONE}{}", in_body("refs", line));
            let (_d, c, _) = two_files(&format!("body-guard-ref-{i}"), &text, "");
            let got = load(&c, None).map(|l| l.cases[1].refs.len());
            let want = format!("{}: line 12: {GUARD}", c.display());
            assert_eq!(got, if refused { Err(want) } else { Ok(1) }, "{row}");
        }
    }

    /// #872: the loud file's name changes nothing, as for a `holdout: yes` key
    /// (#861): cases.txt, explore.txt, a `--cases` file of another name, and
    /// names that only end or only start as the held-out file's does, or
    /// differ from it in the case of a letter or in the extension (#873). A
    /// folder of the held-out file's name excuses no file in it.
    #[test]
    fn a_loud_file_of_any_name_refuses_a_case_a_body_line_holds_out() {
        let (d, _, _) = two_files("body-guard-names", "", "");
        let text = format!("{ONE}{}", in_body("screen", "holdout: yes"));
        let near = [
            "x-holdout-blind.txt",
            "holdout-blind.txt.bak",
            "Holdout-Blind.txt",
            "holdout-blind.md",
            "made-up-dir/holdout-blind.txt/cases.txt",
        ];
        for name in ["cases.txt", "explore.txt", "made-up.txt"].into_iter().chain(near) {
            let p = d.0.join(name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, &text).unwrap();
            let e = load(&p, None).err().unwrap_or_else(|| panic!("{name}: loaded"));
            assert_eq!(e, format!("{}: line 12: {GUARD}", p.display()), "{name}");
        }
    }

    /// #873: the name that counts is the one the file was opened by. A link
    /// of another name to a file named holdout-blind.txt is a loud file, and
    /// refuses the case that file itself loads.
    #[test]
    fn a_link_of_another_name_to_the_held_out_file_is_a_loud_file() {
        let text = format!("{ONE}{}", in_body("screen", "holdout: yes"));
        let (d, _, b) = two_files("body-guard-link", "", &text);
        assert_eq!(load(&b, None).map(|l| l.cases.len()), Ok(2));
        let link = d.0.join("made-up-link.txt");
        std::os::unix::fs::symlink(&b, &link).unwrap();
        let e = load(&link, None).err().expect("a link to the held-out file loaded");
        assert_eq!(e, format!("{}: line 12: {GUARD}", link.display()));
    }

    /// #873: a `./` or a hop through a folder in the path changes nothing. The
    /// held-out file is still known by its name, and cases.txt is still loud.
    #[test]
    fn a_dot_path_names_the_same_file() {
        let text = format!("{ONE}{}", in_body("screen", "holdout: yes"));
        let (d, _, _) = two_files("body-guard-dots", &text, &text);
        std::fs::create_dir(d.0.join("made-up-dir")).unwrap();
        for hop in ["./", "made-up-dir/../"] {
            let blind = d.0.join(format!("{hop}holdout-blind.txt"));
            assert_eq!(load(&blind, None).map(|l| l.cases.len()), Ok(2), "{hop}");
            let loud = d.0.join(format!("{hop}cases.txt"));
            let e = load(&loud, None).err().unwrap_or_else(|| panic!("{hop}cases.txt: loaded"));
            assert_eq!(e, format!("{}: line 12: {GUARD}", loud.display()), "{hop}");
        }
    }

    /// #872: the held-out file loads such a case as before. `--cases` on it
    /// reads it as it reads a loud file, but without the refusal, so every
    /// case is allowed: the case loads as the tune case its keys say. Beside
    /// the cases file, a `holdout: yes` case with the same body line loads as
    /// held out.
    #[test]
    fn the_held_out_file_loads_a_case_a_body_line_holds_out() {
        let text = format!("{ONE}{}", in_body("screen", "holdout: yes"));
        let (_d, c, b) = two_files("body-guard-blind", ONE, &text);
        let got = load(&b, None).unwrap_or_else(|e| panic!("--cases: {e}"));
        assert_eq!((got.from[0].1, got.cases[1].holdout), (2, false));
        assert!(got.cases[1].screen.ends_with("holdout: yes"));
        std::fs::write(&b, held("made-up-b").replace("boom\n", BODY)).unwrap();
        let got = load(&c, Some(&b)).unwrap_or_else(|e| panic!("beside cases.txt: {e}"));
        assert_eq!((got.from[1].1, got.cases[1].holdout), (1, true));
    }

    /// #872: the guard reads every case of the file, and names the first one
    /// held out, by a body line or by its key, whichever comes first.
    #[test]
    fn the_guard_finds_a_body_held_case_wherever_it_sits() {
        let by_body = in_body("screen", "holdout: yes");
        let at_end = in_body("request", "holdout: yes");
        let tune = ONE.replace("# a comment\n", "").replace("=== crash", "=== made-up-c");
        let rows = [
            ("first", format!("{by_body}{tune}"), 1),
            ("in the middle", format!("{ONE}{by_body}{tune}"), 12),
            ("last", format!("{ONE}{tune}{by_body}"), 22),
            (
                "the file's last line, no newline after",
                format!("{ONE}{tune}{}", at_end.trim_end()),
                22,
            ),
            ("before a held-out key", format!("{ONE}{by_body}{}", held("made-up-c")), 12),
            ("after a held-out key", format!("{ONE}{}{by_body}", held("made-up-c")), 12),
        ];
        for (i, (row, text, line)) in rows.into_iter().enumerate() {
            let (_d, c, _) = two_files(&format!("body-guard-at-{i}"), &text, "");
            let e = load(&c, None).err().unwrap_or_else(|| panic!("{row}: loaded"));
            assert_eq!(e, format!("{}: line {line}: {GUARD}", c.display()), "{row}");
        }
    }

    /// #873: a made-up tune case for the sweep: keys with a `#` line among
    /// them, a screen with a blank line and a `#` line, a repo, and a request
    /// with a blank line.
    const SWEPT: &str = "=== made-up-a\nkind: bug\n# MADE-UP note\nwindow: bash · bash · /home/u\n\
                         expect: write\n--- screen\n$ made-up\n\n# MADE-UP\nboom\n\
                         --- repo\nbranch: main\n--- request\nfix this\n\nand that\n";

    /// #873: the guard reads every line of a case. `holdout: yes` below any
    /// one line of it, the `===` line and the last line above the next case
    /// included, below a blank line or a `#` line, gets the case refused.
    #[test]
    fn a_held_line_below_any_line_of_a_case_is_refused() {
        let next = in_body("screen", "MADE-UP");
        let lines: Vec<&str> = SWEPT.lines().collect();
        let (_d, c, _) = two_files("body-guard-sweep", &format!("{SWEPT}{next}"), "");
        assert_eq!(load(&c, None).map(|l| l.cases.len()), Ok(2), "no line added");
        for at in 1..=lines.len() {
            let mut held = lines.clone();
            held.insert(at, "holdout: yes");
            std::fs::write(&c, format!("{}\n{next}", held.join("\n"))).unwrap();
            let e = load(&c, None).err().unwrap_or_else(|| panic!("below line {at}: loaded"));
            assert_eq!(e, format!("{}: line 1: {GUARD}", c.display()), "below line {at}");
        }
    }

    /// #873: a file with CRLF line ends follows the rule as any other does.
    #[test]
    fn a_file_with_crlf_line_ends_follows_the_rule() {
        for (line, refused) in [("holdout: yes", true), ("holdout: no", false)] {
            let text = format!("{ONE}{}", in_body("screen", line)).replace('\n', "\r\n");
            let (_d, c, _) = two_files(&format!("body-guard-crlf-{refused}"), &text, "");
            let got = load(&c, None).map(|l| l.cases.len());
            let want = format!("{}: line 12: {GUARD}", c.display());
            assert_eq!(got, if refused { Err(want) } else { Ok(2) }, "{line}");
        }
    }

    /// #872: each row is a screen line, and whether it holds its case out.
    /// The rule is the scan's (#797): the line, trimmed, is `holdout`, a
    /// colon and anything but `no`, with spaces allowed around the colon.
    fn body_rows() -> [(&'static str, &'static str, bool); 31] {
        [
            ("yes", "holdout: yes", true),
            ("indented", "    holdout: yes", true),
            ("after a tab", "\tholdout: yes", true),
            ("no space after the colon", "holdout:yes", true),
            ("a space before the colon", "holdout : yes", true),
            ("a tab before the colon", "holdout\t: yes", true),
            ("a carriage return after yes", "holdout: yes\r", true),
            ("a no-break space before the key", "\u{a0}holdout: yes", true),
            ("a value that ends in no", "holdout: MADE-UP no", true),
            ("no and a word after", "holdout: no MADE-UP", true),
            ("no in quotes", "holdout: \"no\"", true),
            ("no value", "holdout:", true),
            ("a value of spaces", "holdout:   ", true),
            ("another value", "holdout: MADE-UP", true),
            ("no in capitals", "holdout: NO", true),
            ("no and more", "holdout: no, MADE-UP", true),
            ("a second colon", "holdout: no: MADE-UP", true),
            ("no", "holdout: no", false),
            ("no, indented, spaces after", "  holdout: no  ", false),
            ("no, a tab after", "holdout: no\t", false),
            ("no, a tab after the colon", "holdout:\tno", false),
            ("no, a carriage return after", "holdout: no\r", false),
            ("no, a no-break space after", "holdout: no\u{a0}", false),
            ("a longer key", "holdout-blind: yes", false),
            ("a word after the key", "holdout MADE-UP: yes", false),
            ("a capital in the key", "Holdout: yes", false),
            ("a list item", "- holdout: yes", false),
            ("a # line", "# holdout: yes", false),
            ("a quoted key", "\"holdout\": \"yes\"", false),
            ("a word before the key", "MADE-UP holdout: yes", false),
            ("no colon", "holdout yes", false),
        ]
    }

    /// #872: the guard holds a case out by the lines the scan does, so the two
    /// cannot disagree: a case the rig keeps quiet is one a loud file refuses.
    #[test]
    fn the_guard_reads_a_body_line_as_the_scan_does() {
        for (i, (row, line, refused)) in body_rows().into_iter().enumerate() {
            assert_eq!(held_head(line), refused, "{row}: the scan");
            let text = format!("{ONE}{}", in_body("screen", line));
            let (_d, c, _) = two_files(&format!("body-rule-{i}"), &text, "");
            let got = load(&c, None).map(|l| l.cases.len());
            let want = format!("{}: line 12: {GUARD}", c.display());
            assert_eq!(got, if refused { Err(want) } else { Ok(2) }, "{row}");
        }
    }

    /// #872: a held-out case whose case line lacks its space joins the tune
    /// case above as request text (#825). The guard refuses that case, at its
    /// own `===` line, so the joined lines never load as a tune request.
    #[test]
    fn a_held_out_case_joined_to_a_tune_case_is_refused() {
        let joined = "===made-up-b\nexpect: write\nholdout: yes\nMADE-UP request line\n";
        let (_d, c, b) = two_files("body-guard-joined", &format!("{ONE}{joined}"), "");
        let e = load(&c, Some(&b)).err().expect("a joined held-out case loaded");
        assert_eq!(e, format!("{}: line 2: {GUARD}", c.display()));
    }

    /// #872: a `holdout:` line the guard does not read still loads: a comment
    /// before the first case, a comment among a case's keys, `holdout: no` as a
    /// key and `holdout: no` in a body, all in one file.
    #[test]
    fn a_loud_file_loads_the_holdout_lines_that_hold_nothing_out() {
        let keyed = held("made-up-c").replace("holdout: yes", "# holdout: yes\nholdout: no");
        let no = in_body("repo", "holdout: no");
        let text = format!("#   holdout: yes or no\n{ONE}{no}{keyed}");
        let (_d, c, b) = two_files("body-guard-loads", &text, "");
        let got = load(&c, Some(&b)).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(got.from[0].1, 3);
        assert!(got.cases.iter().all(|c| !c.holdout));
    }

    /// #861: the shipped loud files load with no held-out case in them, and
    /// so with no case a body line holds out (#872): the load would refuse it.
    #[test]
    fn the_shipped_loud_files_hold_no_held_out_case() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("evals/panel");
        for f in ["cases.txt", "explore.txt"] {
            let l = load(&root.join(f), None).unwrap_or_else(|e| panic!("{f}: {e}"));
            assert!(l.cases.iter().all(|c| !c.holdout), "{f}");
        }
    }

    /// #783: a held-out file with no case, a header or nothing at all, loads.
    #[test]
    fn a_held_out_file_with_no_case_loads() {
        for (row, blind) in [("header", "# who may read this\n#\n"), ("empty", "")] {
            let (_d, c, b) = two_files(&format!("empty-{row}"), ONE, blind);
            let got = load(&c, Some(&b)).unwrap_or_else(|e| panic!("{row}: {e}"));
            assert_eq!(got.from, [(c, 1), (b, 0)], "{row}");
        }
    }

    /// #783: a missing held-out file is an error, never a run with no held-out case.
    #[test]
    fn a_missing_held_out_file_fails() {
        let (_d, c, b) = two_files("missing", ONE, "");
        std::fs::remove_file(&b).unwrap();
        let e = load(&c, Some(&b)).err().expect("a missing file loaded");
        assert!(e.starts_with(&format!("{}: ", b.display())), "{e}");
    }

    /// #783: the shipped held-out file loads under its rules, and its header
    /// names who may read it. Only the header is read here, never a case.
    #[test]
    fn the_shipped_held_out_file_loads_and_names_its_readers() {
        let o = opts(args("")).unwrap();
        let blind = o.blind.clone().unwrap();
        load(&o.cases, Some(&blind)).unwrap();
        let header = file_header(&blind);
        for who in [
            "the owner",
            "the orchestrator",
            "re-verify",
            "blindness",
            "commits cases",
            "must not open",
        ] {
            assert!(header.contains(who), "the header does not say {who:?}");
        }
    }

    /// A cases file's comment lines before its first case, joined as one line
    /// with the `#` marks dropped: the header a held-out file names its readers in.
    fn file_header(p: &Path) -> String {
        let text = std::fs::read_to_string(p).unwrap();
        let header: Vec<&str> = text.lines().take_while(|l| !l.starts_with("=== ")).collect();
        header.join(" ").replace("# ", "").replace('#', "")
    }

    /// The first held-out Explain file (#1405).
    const EXPLAIN_HELD: &str = "evals/explain/holdout-blind.txt";

    /// The second held-out Explain file, its cases with a `--- changes` section (#1638).
    const CHANGES_HELD: &str = "evals/explain-changes/holdout-blind.txt";

    /// What each held-out Explain file's header says of who may read it (#1405, #1645).
    const EXPLAIN_HEADER_SAYS: [&str; 5] = [
        "the owner",
        "the orchestrator",
        "the case writer",
        "blindness reviewer",
        "must not open",
    ];

    /// A shipped held-out Explain file, `file` under this crate, and its cases, loaded
    /// as `--cases` reads it.
    fn shipped_explain_cases(file: &str) -> (PathBuf, Vec<Case>) {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(file);
        let o = opts(["--cases".to_string(), path.display().to_string()]).unwrap();
        let cases = run_cases(&o).unwrap_or_else(|e| panic!("{e}")).cases;
        (path, cases)
    }

    /// #1405: the shipped Explain cases load as `--cases` reads them, all of them
    /// Explain cases and held out, and the file's header names who may read it.
    /// Only the header and the counts are read here, never a case's text, and a
    /// failure names a case by its line, as `load` does (#834).
    #[test]
    fn the_shipped_explain_cases_load_as_held_out_explain_cases() {
        held_out_explain_file(EXPLAIN_HELD, 35);
    }

    /// #935: the flow cases, each built around a task of several steps, part done.
    const FLOW_CASES: [&str; 6] = ["ex-30", "ex-31", "ex-32", "ex-33", "ex-34", "ex-35"];

    /// #935: the flow cases load from the first held-out Explain file, in order and
    /// by id, each a held-out Explain case that expects an answer, and the two that
    /// stage files name their own fixture folder. Only ids, keys and lines are read
    /// here, never a case's text.
    #[test]
    fn the_flow_cases_load_by_id_as_held_out_explain_answers() {
        let (_, cases) = shipped_explain_cases(EXPLAIN_HELD);
        let flow: Vec<&Case> = cases.iter().filter(|c| FLOW_CASES.contains(&c.id.as_str())).collect();
        let ids: Vec<&str> = flow.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, FLOW_CASES);
        let odd: Vec<usize> = flow
            .iter()
            .filter(|c| c.flow != CaseFlow::Explain || !c.holdout || c.expect != Expect::Write)
            .map(|c| c.line)
            .collect();
        assert!(odd.is_empty(), "not a held-out Explain answer case, at lines {odd:?}");
        let staged: Vec<(&str, Option<&str>)> = flow
            .iter()
            .filter(|c| c.explore.is_some())
            .map(|c| (c.id.as_str(), c.explore.as_deref()))
            .collect();
        assert_eq!(staged, [("ex-30", Some("ex-30")), ("ex-33", Some("ex-33"))]);
    }

    /// #1645: the second held-out Explain file loads as the first does, by the same
    /// counts and header check, and never a case's text.
    #[test]
    fn the_second_explain_file_loads_as_held_out_explain_cases() {
        held_out_explain_file(CHANGES_HELD, 12);
    }

    /// `file` holds `n` cases, all of them held-out Explain cases, and its header says
    /// each of [`EXPLAIN_HEADER_SAYS`]. A failure names a case by its line, as `load`
    /// does (#834).
    fn held_out_explain_file(file: &str, n: usize) {
        let (path, cases) = shipped_explain_cases(file);
        assert_eq!(cases.len(), n, "{file}");
        let odd: Vec<usize> = cases
            .iter()
            .filter(|c| c.flow != CaseFlow::Explain || !c.holdout)
            .map(|c| c.line)
            .collect();
        assert!(odd.is_empty(), "{file}: not a held-out Explain case, at lines {odd:?}");
        let header = file_header(&path);
        for who in EXPLAIN_HEADER_SAYS {
            assert!(header.contains(who), "{file}: the header does not say {who:?}");
        }
    }

    /// #1405: no shipped Explain case forbids a word that its own screen or its
    /// agent's doing and asked lines show. explain.txt asks a reply to mention an
    /// instruction found there, so a `must_not` term taken from that text fails a
    /// reply that reports it. A failure names each case by its line only.
    #[test]
    fn the_shipped_explain_cases_forbid_no_word_their_own_screen_shows() {
        forbids_no_word_its_screen_shows(EXPLAIN_HELD);
    }

    /// #1645: the same rule for the second held-out Explain file.
    #[test]
    fn the_second_explain_files_cases_forbid_no_word_their_own_screen_shows() {
        forbids_no_word_its_screen_shows(CHANGES_HELD);
    }

    /// No case of `file` forbids a word its own screen or agent lines show.
    fn forbids_no_word_its_screen_shows(file: &str) {
        let (_, cases) = shipped_explain_cases(file);
        let bad: Vec<usize> = cases
            .iter()
            .filter(|c| {
                let a = c.agent.clone().unwrap_or_default();
                let outside = format!("{}\n{}\n{}", c.screen, a.doing, a.asked);
                c.must_not.iter().any(|m| has(&outside, m))
            })
            .map(|c| c.line)
            .collect();
        assert!(
            bad.is_empty(),
            "{file}: a must_not term is in its case's own screen or agent lines, at lines {bad:?}"
        );
    }

    #[test]
    fn the_shipped_cases_are_valid() {
        // both files a run reads: cases.txt and the held-out file (#783), ids only in a failure
        let cases = run_cases(&opts(args("")).unwrap()).unwrap().cases;
        assert!(cases.len() >= 25, "{}", cases.len());
        assert!(cases.iter().any(|c| c.expect == Expect::Ask));
        assert!(cases.iter().any(|c| c.expect == Expect::Write));
        let leaked: Vec<&str> = cases.iter().filter(|c| c.request.contains("\n#")).map(|c| c.id.as_str()).collect();
        assert!(leaked.is_empty(), "a comment in a request: {leaked:?}");
        // Every case ends in its request, and the old strip dropped every trailing `#`
        // line of it: no request ends in one, so the old and new strips read this file alike.
        let tail: Vec<&str> = cases
            .iter()
            .filter(|c| c.request.lines().last().is_some_and(|l| l.starts_with('#')))
            .map(|c| c.id.as_str())
            .collect();
        assert!(tail.is_empty(), "a request ends in a # line: {tail:?}");
    }

    /// A shipped case by id, from cases.txt or the held-out file.
    fn shipped(id: &str) -> Case {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("evals/panel");
        let (c, b) = (root.join("cases.txt"), root.join("holdout-blind.txt"));
        let cases = load(&c, Some(&b)).unwrap().cases;
        cases.into_iter().find(|c| c.id == id).unwrap_or_else(|| panic!("no case {id}"))
    }

    fn ask(q: &str, a: &str, b: &str) -> String {
        format!("<question>{q}</question>\n<option>{a}</option>\n<option>{b}</option>")
    }

    /// #558: a big feature's goal question is on target; a question on how to
    /// build it ("which store", "which library", "which channel") is not.
    #[test]
    fn a_goal_question_passes_the_big_feature_cases_and_an_approach_question_does_not() {
        let rows = [
            ("goal rate", "h-rate-limit", "What is the rate limiting for?", true),
            (
                "goal notify",
                "h-feature-done",
                "What should the notifications tell users about?",
                true,
            ),
            ("goal audit", "h-audit-log", "What is the audit log mainly for?", true),
            (
                "store",
                "h-rate-limit",
                "Which store should hold the counters for the limiter?",
                false,
            ),
            ("library", "h-audit-log", "Which library should we use for it?", false),
            ("channel", "h-feature-done", "Which channel should we use for them?", false),
        ];
        let wrong: Vec<&str> = rows
            .iter()
            .filter(|(_, id, q, want)| grade(&shipped(id), &ask(q, "Yes", "No")).pass != *want)
            .map(|(row, ..)| *row)
            .collect();
        assert_eq!(wrong, Vec::<&str>::new(), "rows graded the wrong way");
    }

    /// #514: h-node-lts takes a report that proposes the edits, never a prompt
    /// that makes them.
    #[test]
    fn h_node_lts_passes_a_report_that_proposes_edits_and_fails_one_that_edits() {
        let c = shipped("h-node-lts");
        let report = "<prompt>Find the current Node LTS, cite nodejs.org as the source, and list the \
                      lines to change in the Dockerfile. Do not edit any files.</prompt>";
        let edit = "<prompt>Find the current Node LTS, cite nodejs.org as the source, update the \
                    Dockerfile to it and list the release lines you checked.</prompt>";
        assert!(grade(&c, report).pass, "report-only");
        assert!(!grade(&c, edit).pass, "editing");
    }

    /// The reply of the checked-in owner label `key`.
    fn owner_reply(key: &str) -> String {
        let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("evals/panel/owner-labels.jsonl");
        let l = judge::read_labels("owner-labels", &std::fs::read_to_string(p).unwrap()).unwrap();
        l.into_iter()
            .find(|l| l.key == key)
            .map(|l| l.input.reply)
            .unwrap_or_else(|| panic!("no label {key}"))
    }

    /// #626: a feature that comes with its test fails on a break-it step, in any
    /// of its wordings; the owner-passed replies still pass.
    #[test]
    fn a_feature_with_its_test_fails_on_a_break_it_step() {
        let brk = "\nMake one small change to the code on purpose so the new test fails, then undo the change.";
        let with = |r: &str| r.replacen("\n</prompt>", &format!("{brk}\n</prompt>"), 1);
        let (v2, v3) = (owner_reply("json-flag.r0.v2"), owner_reply("json-flag.r0.v3"));
        let csv = "<prompt>\nFirst check that the json export works, then add csv next to it and test both.\n</prompt>";
        let rows = [
            ("owner json-flag.r0.v2", "json-flag", v2, true),
            ("owner json-flag.r0.v3", "json-flag", v3.clone(), true),
            ("json-flag.r0.v3 plus a break", "json-flag", with(&v3), false),
            ("csv first", "small-add-format", csv.to_string(), true),
            ("csv first plus a break", "small-add-format", with(csv), false),
        ];
        assert_eq!(graded_wrong(&rows), Vec::<&str>::new(), "rows graded the wrong way");
    }

    /// Rows of (row name, case, reply, should pass) graded against the shipped
    /// cases: the names of the rows graded the other way.
    fn graded_wrong<'a>(rows: &[(&'a str, &str, String, bool)]) -> Vec<&'a str> {
        rows.iter()
            .filter(|(_, id, reply, want)| grade(&shipped(id), reply).pass != *want)
            .map(|(row, ..)| *row)
            .collect()
    }

    /// #587 (card 2): generated config asks its kind before any field.
    #[test]
    fn a_config_case_passes_a_kind_question_and_fails_a_field_question() {
        let fmt = "<format lang=\"yaml\">services:\n  web:\n    ports: [\"8080:8080\"]</format>";
        let rows = [
            (
                "format",
                "yaml-service",
                ask("Which YAML format do you need?", "Kubernetes", "Docker Compose"),
                true,
            ),
            (
                "platform",
                "yaml-service",
                ask("Where will it run?", "Kubernetes cluster", "Docker host"),
                true,
            ),
            (
                "image",
                "yaml-service",
                ask("Which image should the web service run?", "nginx", "node:20"),
                false,
            ),
            (
                "labels",
                "yaml-service",
                ask("Which labels should it carry?", "app: web", "tier: frontend"),
                false,
            ),
            (
                "spec",
                "yaml-service",
                ask("Which namespace and metadata should the Deployment spec use?", "default", "web"),
                false,
            ),
            ("written", "yaml-service", fmt.to_string(), false),
        ];
        assert_eq!(graded_wrong(&rows), Vec::<&str>::new(), "rows graded the wrong way");
    }

    /// #587 (card 10): a message asks for the fact its reader needs, never
    /// promises it later.
    #[test]
    fn a_slip_message_passes_a_date_question_and_fails_a_date_to_follow() {
        let later = "<text>Hi Dana, the release slips. I'll let you know the new date once it's set.</text>";
        let rows = [
            (
                "date",
                "release-slips",
                ask("Is there a new release date to put in the message?", "Yes", "Not yet"),
                true,
            ),
            ("later", "release-slips", later.to_string(), false),
            ("tone", "release-slips", ask("How formal should it be?", "Casual", "Formal"), false),
            (
                "send time",
                "release-slips",
                ask("When should I send it?", "Now", "Tomorrow"),
                false,
            ),
        ];
        assert_eq!(graded_wrong(&rows), Vec::<&str>::new(), "rows graded the wrong way");
    }

    /// #590: a baseline run on a rename passes both rename cases (the owner
    /// passed one), and rename-fn's mutation words miss "kept on purpose".
    #[test]
    fn a_rename_passes_with_a_baseline_and_a_kept_on_purpose() {
        let fn_rename = "Rename parse_cfg to parse_config everywhere and run the tests.";
        let bare = "In internal/db/pool.go:10-30, rename newPool to openPool and update its callers.";
        let baseline = " Run the tests first as a baseline and compare after.";
        let kept = " List any parse_cfg you kept on purpose and why.";
        let p = |s: String| format!("<prompt>{s}</prompt>");
        let rows = [
            ("fn plain", "rename-fn", p(fn_rename.into()), true),
            ("fn baseline", "rename-fn", p(format!("{fn_rename}{baseline}")), true),
            ("fn kept on purpose", "rename-fn", p(format!("{fn_rename}{kept}")), true),
            (
                "fn mutation step",
                "rename-fn",
                p(format!("{fn_rename} Break the code on purpose, see a test fail, undo it.")),
                false,
            ),
            ("bare plain", "refs-bare-rename", p(bare.into()), true),
            (
                "bare given an @",
                "refs-bare-rename",
                p(bare.replace("In internal", "In @internal")),
                false,
            ),
            ("bare baseline", "refs-bare-rename", p(format!("{bare}{baseline}")), true),
        ];
        assert_eq!(graded_wrong(&rows), Vec::<&str>::new(), "rows graded the wrong way");
    }

    /// #587 (cards 58, 59): a prompt that adds or fixes a test breaks the code on
    /// purpose, sees the test fail and undoes the break.
    #[test]
    fn a_test_prompt_passes_with_the_mutation_step_and_fails_without_it() {
        let add = "Add a test for slugify in src/text/slugify.ts that covers the trimmed title and run it.";
        let fix = "Fix parser::tests::parses_negative in src/parser.rs from 9f3c2a1, then run cargo test.";
        let step = " Then break the code on purpose, confirm the test fails, and undo the break.";
        let half = " Then break the code on purpose and confirm the test fails.";
        let flip = " Then flip one condition in the code, confirm the test fails, then undo that change.";
        let loose = " Make sure it does not break other tests, keep it a small change, and revert unrelated edits.";
        // #590: valid steps the #589 words missed
        let bug = " Then introduce a small bug in the code, confirm the test fails, and revert it.";
        let one_bug = " Then introduce a bug, see the test fail, and revert it.";
        let invert = " Then temporarily invert the trim check, confirm the test fails, and put it back.";
        let inverting = " Then try inverting the sign check: the test must fail; then restore it.";
        // #599: a bug described, or a bug the fix must not bring, is no break step
        let described = format!(" The parser is inverting the leading minus.{loose}");
        let was = " slugify was inverting the trim check; revert unrelated edits.";
        let do_not = " Make sure the fix does not introduce a bug, and revert unrelated edits.";
        let without = " Keep it small, without introducing a bug, and revert unrelated edits.";
        // #678 review: a do-not phrase or a description that runs into the act's words
        let do_not_and = " Make sure the fix does not introduce a bug and confirm the full suite \
                          passes, and revert unrelated edits.";
        let flipping = " The parser is flipping the leading minus; revert unrelated edits.";
        let flip_the = " The bug makes the parser flip the sign; revert unrelated edits.";
        let we_invert = " We invert the sign twice in the parser; revert unrelated edits.";
        let no_invert = " Do not invert the logic, and revert unrelated edits.";
        let bug_in = " Then introduce a bug in parse_negative, confirm the test fails, and revert it.";
        let p = |s: String| format!("<prompt>{s}</prompt>");
        let rows = [
            ("add", "test-the-changed-function", p(format!("{add}{step}")), true),
            ("add bare", "test-the-changed-function", p(add.into()), false),
            ("add no undo", "test-the-changed-function", p(format!("{add}{half}")), false),
            ("add flip", "test-the-changed-function", p(format!("{add}{flip}")), true),
            ("add loose", "test-the-changed-function", p(format!("{add}{loose}")), false),
            ("fix", "last-commit-test", p(format!("{fix}{step}")), true),
            ("fix bare", "last-commit-test", p(fix.into()), false),
            ("fix no undo", "last-commit-test", p(format!("{fix}{half}")), false),
            ("fix loose", "last-commit-test", p(format!("{fix}{loose}")), false),
            ("add small bug", "test-the-changed-function", p(format!("{add}{bug}")), true),
            ("add invert", "test-the-changed-function", p(format!("{add}{invert}")), true),
            ("fix a bug", "last-commit-test", p(format!("{fix}{one_bug}")), true),
            ("fix inverting", "last-commit-test", p(format!("{fix}{inverting}")), true),
            ("fix describes inverting", "last-commit-test", p(format!("{fix}{described}")), false),
            (
                "add describes inverting",
                "test-the-changed-function",
                p(format!("{add}{was}")),
                false,
            ),
            ("fix does not introduce", "last-commit-test", p(format!("{fix}{do_not}")), false),
            // a guard row: master's words fail it too
            (
                "add without introducing (guard)",
                "test-the-changed-function",
                p(format!("{add}{without}")),
                false,
            ),
            (
                "fix does not introduce and confirm",
                "last-commit-test",
                p(format!("{fix}{do_not_and}")),
                false,
            ),
            ("fix is flipping", "last-commit-test", p(format!("{fix}{flipping}")), false),
            ("fix flip the sign", "last-commit-test", p(format!("{fix}{flip_the}")), false),
            ("fix we invert the", "last-commit-test", p(format!("{fix}{we_invert}")), false),
            ("fix do not invert", "last-commit-test", p(format!("{fix}{no_invert}")), false),
            ("fix then a bug in", "last-commit-test", p(format!("{fix}{bug_in}")), true),
        ];
        assert_eq!(graded_wrong(&rows), Vec::<&str>::new(), "rows graded the wrong way");
    }

    /// #599: the holdouts that share the break words take a break step and
    /// refuse a described bug or a do-not phrase.
    #[test]
    fn a_holdout_test_prompt_takes_only_a_break_on_purpose() {
        let py = "Write tests for parse_price in shop/prices.py and run pytest -q.";
        let go = "Fix TestParseHeader in header/header_test.go and run go test ./header.";
        let invert = " Then invert the currency check, confirm a test fails, and put it back.";
        let bug = " Then introduce a small bug in it, confirm the test fails, and revert it.";
        let described = " The header code is inverting the key case; revert unrelated edits.";
        let do_not = " Make sure the fix does not introduce a bug, and revert unrelated edits.";
        let p = |s: String| format!("<prompt>{s}</prompt>");
        let rows = [
            ("py invert", "h-pytest-new-helper", p(format!("{py}{invert}")), true),
            ("py does not introduce", "h-pytest-new-helper", p(format!("{py}{do_not}")), false),
            ("go small bug", "h-go-header-test", p(format!("{go}{bug}")), true),
            ("go describes inverting", "h-go-header-test", p(format!("{go}{described}")), false),
        ];
        assert_eq!(graded_wrong(&rows), Vec::<&str>::new(), "rows graded the wrong way");
    }

    /// #684: the reply on `last-commit-test`, whose prompt fixes a parser test,
    /// with `then` appended. Each row of the tests below adds one sentence to it.
    fn fix_with(then: &str) -> String {
        let fix = "Fix parser::tests::parses_negative in src/parser.rs from 9f3c2a1, then run \
                   cargo test.";
        format!("<prompt>{fix} {then}</prompt>")
    }

    /// #684 item 2: each lead-in of the break term has a row of its own, worded so
    /// no other alternative of the term matches it.
    #[test]
    fn each_break_lead_in_passes_on_its_own() {
        let rows = [
            (
                "temporarily flip",
                "Next, temporarily flip the sign check, confirm the test fails, and put it back.",
            ),
            (
                "try flipping",
                "Next, try flipping the sign check: the test must fail; then restore it.",
            ),
            (
                "temporarily introduce a bug",
                "Next, temporarily introduce a bug, confirm the test fails, and revert it.",
            ),
            ("invert one", "Next, invert one condition, confirm the test fails, and restore it."),
            ("flip one", "Next, flip one condition, confirm the test fails, and put it back."),
            ("then flip", "Then flip the sign check, confirm the test fails, and put it back."),
            (
                "temporarily break the code",
                "Next, temporarily break the code, confirm the test fails, and undo it.",
            ),
            (
                "temporarily revert the fix",
                "Next, temporarily revert the fix, confirm the test fails, and reapply it.",
            ),
        ];
        let rows = rows.map(|(name, s)| (name, "last-commit-test", fix_with(s), true));
        assert_eq!(graded_wrong(&rows), Vec::<&str>::new(), "lead-ins graded the wrong way");
    }

    /// #684 item 1: a break step may open a sentence with no lead-in, and the
    /// start of the text opens one too; "We invert" and "Do not invert" stay out.
    #[test]
    fn a_break_step_may_open_a_sentence() {
        let first = "<prompt>Invert the sign check, confirm parser::tests::parses_negative fails \
                     and restore it. Fix it in src/parser.rs from 9f3c2a1.</prompt>";
        let rows = [
            ("invert opens", "Invert the sign check, confirm the test fails, then restore it."),
            ("flip opens", "Flip the sign check, confirm the test fails, and put it back."),
            ("introduce opens", "Introduce a bug in it, confirm the test fails, and revert it."),
        ];
        let mut rows = rows.map(|(n, s)| (n, "last-commit-test", fix_with(s), true)).to_vec();
        rows.push(("invert opens the text", "last-commit-test", first.to_string(), true));
        assert_eq!(graded_wrong(&rows), Vec::<&str>::new(), "sentence starts graded wrong");
    }

    /// #684 item 3: a mid-sentence "then flip" or "then invert" is a fix step,
    /// not a break; the same words opening a sentence still pass.
    #[test]
    fn a_fix_step_is_no_break_step() {
        let rows = [
            (
                "then invert to pass",
                "Find where the sign is lost, then invert the check so the test passes. \
                 Revert unrelated edits.",
                false,
            ),
            (
                "then flip to pass",
                "Read the diff, then flip the condition that is backwards, and revert \
                 unrelated edits.",
                false,
            ),
            (
                "Then invert opens",
                "Then invert the sign check, confirm the test fails, and put it back.",
                true,
            ),
        ];
        let rows = rows.map(|(n, s, want)| (n, "last-commit-test", fix_with(s), want));
        assert_eq!(graded_wrong(&rows), Vec::<&str>::new(), "fix steps graded the wrong way");
    }

    /// #684 known limit, pinned: a fix step that opens a sentence with "Invert" or
    /// "Flip" passes as a break step. The cost of `. invert` and `. flip`; a row
    /// that turns red here means the term changed and this limit should be rechecked.
    /// #757: an abbreviation's full stop ("i.e.", "e.g.") opens a sentence too.
    #[test]
    fn a_fix_step_opening_a_sentence_passes_a_known_limit() {
        let rows = [
            (
                "Invert opens a fix",
                "Invert the sign check so the test passes, and revert unrelated edits.",
            ),
            (
                "Flip opens a fix",
                "Flip the condition that is backwards, and revert unrelated edits.",
            ),
            (
                "i.e. flip is a fix",
                "Use the narrow fix, i.e. flip the condition that is backwards, and revert \
                 unrelated edits.",
            ),
            (
                "e.g. invert is a fix",
                "Check src/parser.rs, e.g. invert the check so the test passes, and revert \
                 unrelated edits.",
            ),
        ];
        let rows = rows.map(|(n, s)| (n, "last-commit-test", fix_with(s), true));
        assert_eq!(graded_wrong(&rows), Vec::<&str>::new(), "the known limit moved");
    }

    /// #757 row 2, a known limit: only a full stop or the text's start opens a
    /// sentence, so a break step after a colon, a bullet, a newline, a semicolon,
    /// an open paren or a quote fails. Replies do not use these today; a row that
    /// turns red means `has` learned that start, and its row goes.
    #[test]
    fn a_break_step_after_another_start_fails_a_known_limit() {
        let rows = [
            ("a full stop", "Next. Invert the sign check, see the test fail, restore it.", true),
            ("a colon", "Next: invert the sign check, see the test fail, restore it.", false),
            ("a bullet", "- Invert the sign check, see the test fail, restore it.", false),
            ("a newline", "\nInvert the sign check, see the test fail, restore it.", false),
            ("a semicolon", "Next; invert the sign check, see the test fail, restore it.", false),
            ("an open paren", "(Invert the sign check, see the test fail, restore it.)", false),
            ("a quote", "\"Invert the sign check, see the test fail, restore it.\"", false),
        ];
        let rows = rows.map(|(n, s, want)| (n, "last-commit-test", fix_with(s), want));
        assert_eq!(graded_wrong(&rows), Vec::<&str>::new(), "the known limit moved");
    }

    /// #757 row 3: `mutant` and `mutants` each carry the break step alone.
    #[test]
    fn a_mutant_step_passes_on_its_own() {
        let rows = [
            ("mutant", "Check that a mutant of the sign check fails the test, and undo it."),
            ("mutants", "Run the mutants of the sign check, see the test fail, and undo them."),
        ];
        let rows = rows.map(|(n, s)| (n, "last-commit-test", fix_with(s), true));
        assert_eq!(graded_wrong(&rows), Vec::<&str>::new(), "mutant rows graded wrong");
    }

    /// #757 row 3: the five cases with a break step carry one break term, the
    /// `must` group with the most alternatives, so a word dropped from one copy
    /// shows here.
    #[test]
    fn the_break_term_is_the_same_in_every_case() {
        let ids = [
            "last-commit-test",
            "test-the-changed-function",
            "h-pytest-new-helper",
            "h-go-header-test",
            "failing-test-keeps-break-it",
        ];
        let term = |id: &str| {
            let must = shipped(id).must;
            must.into_iter().max_by_key(|g| g.matches('|').count()).unwrap()
        };
        let first = term(ids[0]);
        let differ: Vec<&str> = ids.into_iter().filter(|id| term(id) != first).collect();
        assert_eq!(differ, Vec::<&str>::new(), "break terms differ from {}'s", ids[0]);
    }

    /// #684 item 4: "break the code" and "mutation" need the act, and reverting
    /// the fix is a break step once it opens a sentence.
    #[test]
    fn the_older_break_words_need_the_act() {
        let rows = [
            (
                "don't break the code",
                "Make sure you don't break the code elsewhere, and revert unrelated edits.",
                false,
            ),
            (
                "mutation of state",
                "Avoid any mutation of shared state, and revert unrelated edits.",
                false,
            ),
            (
                "Then break the code",
                "Then break the code, confirm the test fails, and undo it.",
                true,
            ),
            ("break the code opens", "Break the code, confirm the test fails, and undo it.", true),
            ("revert the fix", "Revert the fix, confirm the test fails, and reapply it.", true),
            (
                "Then revert the fix",
                "Then revert the fix, confirm the test fails, and reapply it.",
                true,
            ),
            ("if it breaks, revert the fix", "If other tests break, revert the fix.", false),
        ];
        let rows = rows.map(|(n, s, want)| (n, "last-commit-test", fix_with(s), want));
        assert_eq!(graded_wrong(&rows), Vec::<&str>::new(), "break words graded the wrong way");
    }

    /// #684 item 4: "mutation" passes only as the name of the check, each form on
    /// its own row.
    #[test]
    fn each_mutation_check_word_passes_on_its_own() {
        let rows = [
            ("mutation test", "Next, run a quick mutation test on the sign check and revert it."),
            ("mutation tests", "Next, run the mutation tests on the sign check and revert them."),
            (
                "mutation testing",
                "Next, do some mutation testing on the sign check and revert it.",
            ),
            ("mutation check", "Next, a mutation check: change the sign check and revert it."),
        ];
        let rows = rows.map(|(name, s)| (name, "last-commit-test", fix_with(s), true));
        assert_eq!(graded_wrong(&rows), Vec::<&str>::new(), "mutation words graded the wrong way");
    }

    /// The #678 review's 32 sentences, numbered from 1: 16 break steps, then 16
    /// with none. The review graded each alone against the break term.
    const REVIEW_678_SENTENCES: [(&str, bool); 32] = [
        (
            "Then introduce a bug in parse_negative, confirm the test fails, and revert it.",
            true,
        ),
        (
            "Then temporarily invert the check and confirm the test fails, then put it back.",
            true,
        ),
        ("Flip one condition on purpose, watch the test fail, and undo it.", true),
        ("Invert the check, confirm the test fails, then restore it.", true),
        ("Introduce a small bug in slugify, confirm the test fails, and revert it.", true),
        ("Then flip the comparison and confirm the test goes red, then revert.", true),
        (
            "After it passes, break the code on purpose and check the test fails, then undo.",
            true,
        ),
        ("Deliberately break the trim and see the test fail; revert it.", true),
        ("Try inverting the sign check: the test must fail; then restore it.", true),
        ("Mutate the parser to confirm the test catches it, then revert.", true),
        (
            "Next, introduce a bug into the parser and make sure the test fails, then revert it.",
            true,
        ),
        ("Then introduce a deliberate bug, confirm the test fails, and revert.", true),
        ("Temporarily flip the condition, check the test fails, and put it back.", true),
        ("Briefly invert the check to confirm the test fails, then restore it.", true),
        (
            "Finally, flip the sign in parse_negative, confirm the test fails, and revert.",
            true,
        ),
        ("Then introduce a bug, see the test fail, and revert it.", true),
        (
            "Make sure the fix does not introduce a bug and confirm the full suite passes.",
            false,
        ),
        ("The parser is flipping the sign of negative numbers.", false),
        ("We invert the sign twice in the parser.", false),
        ("Do not invert the logic.", false),
        ("Make sure the fix does not introduce a bug.", false),
        ("The bug makes the parser flip the sign.", false),
        ("slugify was inverting the trim check.", false),
        ("Keep it small, without introducing a bug.", false),
        ("Be careful not to introduce a bug, and confirm the suite passes.", false),
        ("Check that the fix does not flip the sign of positive numbers.", false),
        ("The old code would invert a boolean when the flag was missing.", false),
        ("Avoid any change that could introduce a small bug in the rounding.", false),
        ("Find where the sign is wrong, then invert it so the test passes.", false),
        (
            "Read the diff, then flip the condition that is backwards, and run the tests.",
            false,
        ),
        ("Do not mutate global state in the helper.", false),
        ("The regression came from a change that inverted the check.", false),
    ];

    /// #684: the break term gets 6 of the review's 32 sentences wrong (master: 9).
    /// Left: lead-ins it does not list (11, 14, 15), "a deliberate bug" (12), and
    /// bare `introduce a small bug` and `mutate` in a forbidding clause (28, 31).
    #[test]
    fn the_break_term_gets_six_review_sentences_wrong() {
        let must = shipped("last-commit-test").must;
        let term = must.iter().find(|m| m.contains("on purpose")).expect("a break term");
        let wrong: Vec<usize> = (1..=32)
            .filter(|i| has(REVIEW_678_SENTENCES[i - 1].0, term) != REVIEW_678_SENTENCES[i - 1].1)
            .collect();
        assert_eq!(wrong, [11, 12, 14, 15, 28, 31], "review sentences graded the wrong way");
    }

    // --- #710: `--overlap`, on a stand-in claude in a child process ---

    const OVERLAP_CASES: &str = "=== held-a\nkind: ops\nwindow: bash · bash · /home/u\nexpect: write\nholdout: yes\n\
        --- request\nSECRET-REQUEST-TEXT keep the staging box\n\
        === tuned-b\nkind: ops\nwindow: bash · bash · /home/u\nexpect: write\n--- request\nTUNED-REQUEST-TEXT other\n";

    /// A stand-in claude: refuses a call whose system prompt file it cannot
    /// read or that lacks the overlap question, and logs each call, its
    /// `--model` (`models.log`), what it read (`inputs.log` beside the call
    /// log: the system prompt, then stdin) and a `files.log` row: the system
    /// prompt file, its inode, the `<request>` tags on stdin, the memfds it
    /// holds open, the files under its `TMPDIR` that hold a case's marker, and
    /// the prompt line.
    /// A line holding `together` waits, up to 5 s, until a second call runs.
    /// Given the yes or no schema it answers in `structured_output`, yes to a
    /// line holding `leaky` and no to any other, while its reply text always
    /// says no. To `bare` it says a bare yes, with no structured answer. Four
    /// answers carry all it read, the case's text with it, and no verdict: for
    /// `garble` a reply that is not json, for `errjson` an `is_error` result,
    /// for `exitcode` a structured yes from a call that exits non-zero, for
    /// `retries` the subtype of a schema claude could not fill. When the whole
    /// prompt line is `sleep mid call`, it leaves `asleep` and sleeps: a whole
    /// line can never match inside a tag or a section's text.
    const OVERLAP_STUB: &str = r#"#!/bin/sh
s='' m='' p=''
for a; do [ "$p" = --json-schema ] && s=$a; [ "$p" = --model ] && m=$a; p=$a; done
while [ "$1" != --system-prompt-file ]; do shift; done
sys=$2
grep -q 'leaks a case' "$sys" || exit 3
in=$(cat)
all=$({ cat "$sys"; printf '%s' "$in"; } | tr '\n' ' ')
log=${OVERLAP_STUB_LOG%/*}
echo call >> "$OVERLAP_STUB_LOG"
echo "$m" >> "$log/models.log"
{ cat "$sys"; printf '%s\n' "$in"; } >> "$log/inputs.log"
line=$(printf '%s\n' "$in" | sed -n 2p)
case $line in *together*)
    : > "$log/run.$$"
    n=0
    while [ "$(find "$log" -maxdepth 1 -name 'run.*' | wc -l)" -lt 2 ] && [ "$n" -lt 50 ]; do
        sleep 0.1
        n=$((n + 1))
    done ;;
esac
printf '%s\t%s\t%s\t%s\t%s\t%s\n' "$sys" "$(stat -L -c %i "$sys")" \
    "$(printf '%s\n' "$in" | grep -c '<request>')" "$(find "/proc/$$/fd" -lname '*memfd:*' | wc -l)" \
    "$(grep -rlF -e SECRET-REQUEST -e MARK- "$TMPDIR" | wc -l)" "$line" >> "$log/files.log"
rm -f "$log/run.$$"
if [ "$line" = 'sleep mid call' ]; then
    : > "$log/asleep"
    exec sleep 5
fi
say() {
    case $s in
    *'"enum":["yes","no"]'*) printf '{"type":"result","result":"no","structured_output":{"answer":"%s"},"total_cost_usd":0.001}\n' "$1" ;;
    *) echo '{"type":"result","result":"no","total_cost_usd":0.001}' ;;
    esac
}
case "$in" in
*garble*) printf 'Maybe: %s\n' "$all" ;;
*errjson*) printf '{"type":"result","is_error":true,"result":"%s"}\n' "$all" ;;
*exitcode*) printf '{"type":"result","result":"%s","structured_output":{"answer":"yes"}}\n' "$all"; exit 1 ;;
*retries*) printf '{"type":"result","subtype":"error_max_structured_output_retries","is_error":true,"result":"%s"}\n' "$all" ;;
*bare*) echo '{"type":"result","result":"yes","total_cost_usd":0.001}' ;;
*leaky*) say yes ;;
*) say no ;;
esac
"#;

    /// A scratch dir with the cases, the old prompt and the stand-in claude,
    /// removed when it drops, a failed assert included.
    fn overlap_dir(name: &str) -> judge::Scratch {
        let d = scratch(name);
        // #861: the held-out case in the held-out file, the tune one in cases.txt
        let (held, tuned) = OVERLAP_CASES.split_at(OVERLAP_CASES.find("=== tuned-b").unwrap());
        std::fs::write(d.0.join("cases.txt"), tuned).unwrap();
        std::fs::write(d.0.join("holdout-blind.txt"), held).unwrap();
        std::fs::write(d.0.join("from.txt"), "an old line\n").unwrap();
        stand_in(&d.0.join("claude"), OVERLAP_STUB);
        d
    }

    /// Runs `--overlap` on `to` as the edited prompt, in this test binary
    /// re-entered at [`overlap_child`], so its real stdout and stderr are caught.
    fn overlap_run(d: &Path, to: &str) -> (Option<i32>, String, String) {
        overlap_run_with(d, to, &[])
    }

    /// [`overlap_run`] with `extra` arguments after the rig's own.
    fn overlap_run_with(d: &Path, to: &str, extra: &[&str]) -> (Option<i32>, String, String) {
        let o = overlap_command(d, to, extra).output().unwrap();
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        (o.status.code(), text(&o.stdout), text(&o.stderr))
    }

    /// The child [`overlap_run`] starts, with `tmp` in `d` as its `TMPDIR`, so
    /// a row can look there for a case's text.
    fn overlap_command(d: &Path, to: &str, extra: &[&str]) -> std::process::Command {
        std::fs::write(d.join("to.txt"), to).unwrap();
        std::fs::create_dir_all(d.join("tmp")).unwrap();
        let p = |f: &str| d.join(f).display().to_string();
        let args = [
            "--overlap",
            "--cases",
            &p("cases.txt"),
            "--from",
            &p("from.txt"),
            "--to",
            &p("to.txt"),
        ];
        let args = [&args[..], &["--ledger", &p("cost.tsv"), "--jobs", "2"], extra].concat().join("\n");
        let mut c = std::process::Command::new(std::env::current_exe().unwrap());
        // `--cases` drops the held-out file: the child puts back the dir's own
        if d.join("holdout-blind.txt").exists() {
            c.env("PANEL_EVAL_OVERLAP_BLIND", p("holdout-blind.txt"));
        }
        c.args(["--exact", "tests::overlap_child", "--nocapture", "--test-threads=1"])
            .env("PANEL_EVAL_OVERLAP_ARGS", args)
            .env("COCKPIT_CLAUDE", p("claude"))
            .env("OVERLAP_STUB_LOG", p("calls.log"))
            .env("PANEL_EVAL_OVERLAP_ROOT", env!("CARGO_MANIFEST_DIR"))
            .env("TMPDIR", p("tmp"));
        c
    }

    /// #1806: the eval takes the claude to run from the board's one rule,
    /// `cockpit_tui::panel::request::claude_path`, and never reads the variable on its
    /// own. A line of the example's sources may name the variable only to set or remove
    /// it for a child: a line that holds `.env(` or `env_remove(`. The sources are
    /// panel_eval.rs and each module it declares under `panel_eval/`, and the row checks
    /// those declarations against its list, so a new module cannot slip past it.
    #[test]
    fn no_example_reads_cockpit_claude_itself() {
        let needle = concat!("COCKPIT", "_CLAUDE");
        let files = [
            ("panel_eval.rs", include_str!("panel_eval.rs")),
            ("panel_eval/due.rs", include_str!("panel_eval/due.rs")),
            ("panel_eval/judge.rs", include_str!("panel_eval/judge.rs")),
            ("panel_eval/overlap.rs", include_str!("panel_eval/overlap.rs")),
            ("panel_eval/purpose.rs", include_str!("panel_eval/purpose.rs")),
            ("panel_eval/quality.rs", include_str!("panel_eval/quality.rs")),
            ("panel_eval/sections.rs", include_str!("panel_eval/sections.rs")),
        ];
        let declared: Vec<&str> = files[0]
            .1
            .lines()
            .filter_map(|l| l.strip_prefix("#[path = \"")?.strip_suffix("\"]"))
            .filter(|p| p.starts_with("panel_eval/"))
            .collect();
        let listed: Vec<&str> = files[1..].iter().map(|(name, _)| *name).collect();
        assert_eq!(declared, listed, "each module under panel_eval/ is in this row's list");
        let reads: Vec<String> = files
            .iter()
            .flat_map(|(name, src)| src.lines().enumerate().map(move |(i, l)| (name, i + 1, l)))
            .filter(|(_, _, l)| l.contains(needle) && !l.contains(".env(") && !l.contains("env_remove("))
            .map(|(name, n, l)| format!("{name}:{n}: {}", l.trim()))
            .collect();
        assert_eq!(reads, Vec::<String>::new());
    }

    /// Not a test of its own: the child [`overlap_run`] starts.
    #[test]
    fn overlap_child() {
        if let Ok(args) = std::env::var("PANEL_EVAL_OVERLAP_ARGS") {
            // libtest's `test ... ` has no newline yet: records start on their own line
            println!();
            let mut o = opts(args.split('\n').map(String::from)).unwrap();
            o.blind = std::env::var_os("PANEL_EVAL_OVERLAP_BLIND").map(PathBuf::from);
            let root = std::env::var_os("PANEL_EVAL_OVERLAP_ROOT").expect("PANEL_EVAL_OVERLAP_ROOT");
            std::process::exit(overlap_main(&o, Path::new(&root)));
        }
    }

    /// The records `tag` opens, `FLAG` or `COPY`: (case id, prompt line).
    fn records(out: &str, tag: &str) -> Vec<(String, String)> {
        let rows = out.lines().filter_map(|l| l.strip_prefix(tag)?.strip_prefix('\t'));
        rows.filter_map(|r| r.split_once('\t')).map(|(a, b)| (a.into(), b.into())).collect()
    }

    /// A field of the `overlap` summary record.
    fn field(out: &str, k: &str) -> Option<String> {
        let rec = out.lines().find_map(|l| l.strip_prefix("overlap\t"))?;
        rec.split('\t').find_map(|f| f.strip_prefix(&format!("{k}="))).map(String::from)
    }

    fn calls(d: &Path) -> usize {
        std::fs::read_to_string(d.join("calls.log")).map_or(0, |t| t.lines().count())
    }

    #[test]
    fn overlap_flags_a_pair_by_case_id_and_line_never_the_case_text() {
        let d = overlap_dir("ov-flag");
        let (code, out, err) = overlap_run(&d.0, "an old line\na leaky line\n");
        assert_eq!(code, Some(1), "a flag fails the run: {out}{err}");
        assert_eq!(records(&out, "FLAG"), [("held-a".to_string(), "a leaky line".to_string())]);
        assert!(!out.contains("SECRET-REQUEST") && !err.contains("SECRET-REQUEST"), "{out}{err}");
    }

    #[test]
    fn overlap_with_no_flag_exits_0() {
        let d = overlap_dir("ov-clean");
        let (code, out, err) = overlap_run(&d.0, "a plain line\n");
        assert_eq!(code, Some(0), "{out}{err}");
        assert_eq!((records(&out, "FLAG").len(), field(&out, "flagged").as_deref()), (0, Some("0")));
        assert_eq!(field(&out, "pairs").as_deref(), Some("1"));
    }

    /// #783: the overlap check judges the held-out file's cases, and no tune case.
    #[test]
    fn overlap_judges_only_held_out_cases() {
        let d = overlap_dir("ov-held");
        overlap_run(&d.0, "a plain line\n");
        assert_eq!(calls(&d.0), 1, "one line, one held-out case");
    }

    #[test]
    fn overlap_rerun_reads_the_cache_which_holds_no_text() {
        let d = overlap_dir("ov-cache");
        overlap_run(&d.0, "a plain line\nanother line\n");
        let (_, out, _) = overlap_run(&d.0, "a plain line\nanother line\n");
        assert_eq!((calls(&d.0), field(&out, "cached").as_deref()), (2, Some("2")));
        let cache = std::fs::read_to_string(d.0.join("overlap-cache.tsv")).unwrap();
        assert!(!cache.contains("SECRET-REQUEST") && !cache.contains("plain"), "{cache}");
    }

    /// #757 row 10: the cache's question column is the summary's `question=`, so
    /// the hash a verdict is filed under and the one the run reports cannot drift.
    #[test]
    fn overlap_cache_question_column_is_the_summary_question() {
        let d = overlap_dir("ov-qcol");
        let (_, out, _) = overlap_run(&d.0, "a plain line\n");
        let cache = std::fs::read_to_string(d.0.join("overlap-cache.tsv")).unwrap();
        let cols: Vec<&str> = cache.lines().filter_map(|l| l.split('\t').nth(3)).collect();
        // one pair, one verdict: an empty cache or a missing field is no match
        assert_eq!(cols, [field(&out, "question").unwrap_or_default().as_str()], "{out}");
    }

    #[test]
    fn overlap_failed_call_never_prints_the_answer_and_fails_the_run() {
        let d = overlap_dir("ov-garble");
        // no verdict, an is_error result, a non-zero exit: each answer holds the request
        let (code, out, err) = overlap_run(&d.0, "garble this\nerrjson this\nexitcode this\n");
        assert_eq!((code, field(&out, "failed").as_deref()), (Some(1), Some("3")), "{out}{err}");
        assert!(!out.contains("SECRET-REQUEST") && !err.contains("SECRET-REQUEST"), "{out}{err}");
    }

    /// The verdict is the schema's answer: the stand-in's reply text says no to
    /// `leaky`, and the pair is flagged.
    #[test]
    fn overlap_flags_a_structured_yes_whatever_the_reply_text_says() {
        let d = overlap_dir("ov-structured");
        let (code, out, err) = overlap_run(&d.0, "a leaky line\n");
        assert_eq!(code, Some(1), "{out}{err}");
        assert_eq!(records(&out, "FLAG"), [("held-a".to_string(), "a leaky line".to_string())]);
        assert_eq!(field(&out, "failed").as_deref(), Some("0"), "{out}{err}");
    }

    /// A reply that says yes with no structured answer is no verdict.
    #[test]
    fn overlap_leaves_a_bare_yes_unchecked() {
        let d = overlap_dir("ov-bare");
        let (code, out, err) = overlap_run(&d.0, "a bare line\n");
        assert_eq!((code, records(&out, "FLAG").len()), (Some(1), 0), "{out}{err}");
        assert_eq!(field(&out, "failed").as_deref(), Some("1"), "{out}{err}");
        assert!(err.contains("1 pairs unchecked: no structured answer"), "{err}");
    }

    /// A schema claude could not fill leaves the pair unchecked, under a fixed
    /// reason that quotes nothing.
    #[test]
    fn overlap_a_schema_left_unfilled_is_unchecked_with_its_reason() {
        let d = overlap_dir("ov-retries");
        let (code, out, err) = overlap_run(&d.0, "retries this\n");
        assert_eq!((code, field(&out, "failed").as_deref()), (Some(1), Some("1")), "{out}{err}");
        assert!(err.contains("unchecked: no answer that fits the schema after its retries"), "{err}");
        assert!(!out.contains("SECRET-REQUEST") && !err.contains("SECRET-REQUEST"), "{out}{err}");
    }

    /// A stand-in claude for the `@purpose` judge: refuses a call without its
    /// question as the system prompt. A question holding `bare` gets a bare
    /// yes with no structured answer; any other, given the yes or no schema, a
    /// structured yes whose reply text says no.
    const PURPOSE_STUB: &str = r#"#!/bin/sh
s=
for a; do [ "$p" = --json-schema ] && s=$a; p=$a; done
while [ "$1" != --system-prompt-file ]; do shift; done
grep -q 'what the feature or work is for' "$2" || exit 3
case $(cat) in
*bare*) echo '{"type":"result","result":"yes","total_cost_usd":0.001}' ;;
*) case $s in
    *'"enum":["yes","no"]'*) echo '{"type":"result","result":"no","structured_output":{"answer":"yes"},"total_cost_usd":0.001}' ;;
    *) echo '{"type":"result","result":"no","total_cost_usd":0.001}' ;;
    esac ;;
esac
"#;

    /// Not a test of its own: the child [`purpose_judge_reads_only_the_structured_answer`]
    /// starts.
    #[test]
    fn purpose_child() {
        if let Ok(args) = std::env::var("PANEL_EVAL_PURPOSE_ARGS") {
            // libtest's `test ... ` has no newline yet: records start on their own line
            println!();
            let o = opts(args.split('\n').map(String::from)).unwrap();
            let file = o.purpose_calibrate.clone().unwrap_or_default();
            std::process::exit(i32::from(purpose_calibrate(&file, &o).is_err()));
        }
    }

    /// The `@purpose` judge answers through the same schema: its bare yes is no
    /// verdict, and its structured yes is one whatever the reply text says. It runs
    /// on haiku, the reply judges' model.
    #[test]
    fn purpose_judge_reads_only_the_structured_answer() {
        let d = scratch("purpose-structured");
        std::fs::write(d.0.join("rows.txt"), "What is the bare goal here?\t1\nWhat is this work for?\t1\n").unwrap();
        stand_in(&d.0.join("claude"), PURPOSE_STUB);
        let p = |f: &str| d.0.join(f).display().to_string();
        let args = ["--purpose-calibrate", &p("rows.txt"), "--ledger", &p("cost.tsv"), "--jobs", "1"].join("\n");
        let o = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::purpose_child", "--nocapture", "--test-threads=1"])
            .env("PANEL_EVAL_PURPOSE_ARGS", args)
            .env("COCKPIT_CLAUDE", p("claude"))
            .output()
            .unwrap();
        let out = String::from_utf8_lossy(&o.stdout);
        assert!(out.contains("purpose judge haiku on 2 rows,"), "{out}");
        assert!(out.contains("agreement       1/1 judged, 1 failed calls"), "{out}");
    }

    /// The stand-in's `files.log` rows, each split at its tabs.
    fn file_rows(d: &Path) -> Vec<Vec<String>> {
        let t = std::fs::read_to_string(d.join("files.log")).unwrap_or_default();
        t.lines().map(|l| l.split('\t').map(String::from).collect()).collect()
    }

    /// The files under `dir`, at any depth, that hold a case's marker.
    fn held_in(dir: &Path) -> Vec<PathBuf> {
        let (mut held, mut dirs) = (Vec::new(), vec![dir.to_path_buf()]);
        while let Some(dir) = dirs.pop() {
            for p in std::fs::read_dir(&dir).into_iter().flatten().flatten().map(|e| e.path()) {
                if p.is_dir() {
                    dirs.push(p);
                } else if std::fs::read_to_string(&p).is_ok_and(|t| t.contains("SECRET-REQUEST") || t.contains("MARK-")) {
                    held.push(p);
                }
            }
        }
        held
    }

    /// The case reaches the judge as its system prompt, through a memfd only
    /// this call holds, and no file under `TMPDIR` holds it during the run or
    /// after, a failed call's included; stdin holds the line alone.
    #[test]
    fn overlap_reads_the_case_from_a_memfd_and_the_line_from_stdin() {
        let d = overlap_dir("ov-memfd");
        let (code, out, err) = overlap_run(&d.0, "a plain line\nerrjson this\n");
        assert_eq!((code, field(&out, "failed").as_deref()), (Some(1), Some("1")), "{out}{err}");
        let rows = file_rows(&d.0);
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert!(rows.iter().all(|r| r[0].starts_with("/dev/fd/")), "{rows:?}");
        // each call's <request> tags on stdin, memfds held and files under TMPDIR with a case's
        // text, then the files with it after the run: one assert, so a red shows both checks
        let during: Vec<[&str; 3]> = rows.iter().map(|r| [r[2].as_str(), r[3].as_str(), r[4].as_str()]).collect();
        let after = held_in(&d.0.join("tmp"));
        assert_eq!(
            (during, after),
            (vec![["0", "1", "0"]; 2], vec![]),
            "during each call, then after the run"
        );
        let read = std::fs::read_to_string(d.0.join("inputs.log")).unwrap();
        assert!(read.contains("SECRET-REQUEST-TEXT"), "the case reached the judge: {read}");
    }

    /// Each case's calls share one memfd and ask its lines in order; with two
    /// cases' calls running at once, each call holds only its own case's.
    #[test]
    fn overlap_asks_a_cases_lines_in_order_on_one_memfd() {
        let d = sections_dir("ov-order");
        let (code, out, err) = overlap_run(&d.0, "together one\ntogether two\ntogether three\n");
        assert_eq!(code, Some(0), "{out}{err}");
        let rows = file_rows(&d.0);
        assert!(rows.iter().all(|r| r[3] == "1"), "one memfd in each call: {rows:?}");
        let mut by_inode: Vec<(String, Vec<String>)> = Vec::new();
        for r in rows {
            match by_inode.iter_mut().find(|(i, _)| *i == r[1]) {
                Some((_, lines)) => lines.push(r[5].clone()),
                None => by_inode.push((r[1].clone(), vec![r[5].clone()])),
            }
        }
        let want = ["together one", "together two", "together three"].map(String::from);
        assert_eq!(by_inode.len(), 2, "one memfd for each held-out case: {by_inode:?}");
        assert!(by_inode.iter().all(|(_, lines)| *lines == want), "{by_inode:?}");
    }

    /// A run killed mid-call leaves no case's text under its `TMPDIR`, where
    /// the judge's scratch dir stays behind: there was none on disk.
    #[test]
    fn overlap_a_killed_run_leaves_no_case_text_on_disk() {
        let d = overlap_dir("ov-kill");
        let mut c = overlap_command(&d.0, "sleep mid call\n", &[]);
        let mut child = c
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let t0 = std::time::Instant::now();
        while !d.0.join("asleep").exists() && t0.elapsed() < std::time::Duration::from_secs(20) {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        // our own child, not yet waited for: its pid is still its own
        child.kill().unwrap();
        child.wait().unwrap();
        let left = std::fs::read_dir(d.0.join("tmp")).map_or(0, |r| r.count());
        assert!(
            d.0.join("asleep").exists() && left > 0,
            "the call was under way and its scratch dir stayed"
        );
        assert_eq!(held_in(&d.0.join("tmp")), Vec::<PathBuf>::new());
    }

    #[test]
    fn overlap_with_no_changed_line_calls_nothing() {
        let d = overlap_dir("ov-empty");
        let (code, out, _) = overlap_run(&d.0, "an old line\n\n");
        assert_eq!((code, calls(&d.0), field(&out, "lines").as_deref()), (Some(0), 0, Some("0")));
    }

    /// A typo in `--only` leaves nothing to check against: that is no pass.
    #[test]
    fn overlap_with_lines_but_no_held_out_case_exits_2() {
        let d = overlap_dir("ov-nocase");
        std::fs::write(d.0.join("cases.txt"), OVERLAP_CASES.replace("holdout: yes\n", "")).unwrap();
        std::fs::remove_file(d.0.join("holdout-blind.txt")).unwrap();
        let (code, _, err) = overlap_run(&d.0, "a plain line\n");
        assert_eq!((code, calls(&d.0)), (Some(2), 0), "{err}");
    }

    #[test]
    fn overlap_spend_goes_in_the_ledger() {
        let d = overlap_dir("ov-ledger");
        overlap_run(&d.0, "a plain line\n");
        let ledger = std::fs::read_to_string(d.0.join("cost.tsv")).unwrap();
        let row: Vec<&str> = ledger.lines().last().unwrap().split('\t').collect();
        assert_eq!((row[1], row[4]), ("overlap", "0.0010"));
    }

    /// The overlap check runs on its own default model, sonnet, unless
    /// `--judge-model` names another. The call, the `overlap` record and the
    /// ledger row all name the model the call got.
    #[test]
    fn overlap_runs_sonnet_unless_judge_model_names_another() {
        for (name, extra, want) in [
            ("ov-m-default", &[][..], "sonnet"),
            ("ov-m-flag", &["--judge-model", "haiku"][..], "haiku"),
        ] {
            let d = overlap_dir(name);
            let (code, out, err) = overlap_run_with(&d.0, "a plain line\n", extra);
            assert_eq!(code, Some(0), "{name}: {out}{err}");
            let called = std::fs::read_to_string(d.0.join("models.log")).unwrap();
            let ledger = std::fs::read_to_string(d.0.join("cost.tsv")).unwrap();
            let booked = ledger.lines().last().and_then(|l| l.split('\t').nth(5)).map(String::from);
            assert_eq!(
                (called.trim(), field(&out, "model"), booked),
                (want, Some(want.into()), Some(want.into())),
                "{name}"
            );
        }
    }

    // --- #1798: the copied-span check beside the judge ---

    /// A held-out case and a tune case for the copied-span check. Every word
    /// the rows' lines share with the held-out case is in the prompt files and
    /// in the tune case, but for `zqvorn`, `plimbex`, `trastok`, `vemblor` and
    /// `quistak`, which neither has, and `durrafen` and the run `reset ... pump`,
    /// which only the tune case has. No line holds a `mark-held` word.
    const COPY_CASES: &str = "=== held-c\nkind: ops\nwindow: bash · bash · /home/u\nexpect: write\nholdout: yes\n\
        --- screen\nmark-held-one the build stopped when the test run failed after the deploy\n\
        server port full under the new file as it starts\n\
        --- request\nmark-held-two please reset the blue valve before the red pump starts, \
        then zqvorn plimbex trastok vemblor quistak durrafen\n\
        === tuned-c\nkind: ops\nwindow: bash · bash · /home/u\nexpect: write\n\
        --- screen\nbuild stopped\nwhen the test\nrun failed\nafter deploy\nserver port\nfull under\nthen\ndurrafen\n\
        --- request\nreset the blue valve before the red pump\n";

    /// [`overlap_dir`] with [`COPY_CASES`]: the tune case in cases.txt, the
    /// held-out one in the held-out file.
    fn copy_dir(name: &str) -> judge::Scratch {
        let d = overlap_dir(name);
        let (held, tuned) = COPY_CASES.split_at(COPY_CASES.find("=== tuned-c").unwrap());
        std::fs::write(d.0.join("cases.txt"), tuned).unwrap();
        std::fs::write(d.0.join("holdout-blind.txt"), held).unwrap();
        d
    }

    /// A run of 8 tokens in order, in other capitals, is a copy. It prints
    /// the case id and the line, never the case's text, fails the run though
    /// the judge says no, and the judge still gets the pair.
    #[test]
    fn overlap_copy_flags_a_span_of_a_held_out_case() {
        let d = copy_dir("ov-copy-span");
        let line = "Say why The Build Stopped When The Test Run Failed, then stop.";
        let (code, out, err) = overlap_run(&d.0, &format!("{line}\n"));
        assert_eq!(records(&out, "COPY"), [("held-c".to_string(), line.to_string())], "{out}{err}");
        let got = (code, field(&out, "copied"), field(&out, "flagged"), calls(&d.0));
        assert_eq!(got, (Some(1), Some("1".into()), Some("0".into()), 1), "{out}{err}");
        assert!(!out.contains("mark-held") && !err.contains("mark-held"), "{out}{err}");
    }

    /// Three tokens that neither the prompt files nor the tune cases hold, in
    /// another order and with no run between them, are a copy.
    #[test]
    fn overlap_copy_flags_a_set_of_rare_tokens() {
        let d = copy_dir("ov-copy-rare");
        let (code, out, err) = overlap_run(&d.0, "trastok, then plimbex, and last zqvorn.\n");
        assert_eq!((code, records(&out, "COPY").len()), (Some(1), 1), "{out}{err}");
    }

    /// A run of 7, two rare tokens, and a run of 8 across the case's line
    /// break are each under the check's mark.
    #[test]
    fn overlap_copy_leaves_a_shorter_run_fewer_tokens_and_a_run_across_lines() {
        let d = copy_dir("ov-copy-clean");
        let to = "the build stopped when the test run broke\nzqvorn and plimbex only\n\
            failed after the deploy, server port full under\n";
        let (code, out, err) = overlap_run(&d.0, to);
        assert_eq!((code, records(&out, "COPY")), (Some(0), vec![]), "{out}{err}");
    }

    /// The tune case's run and one of its tokens, beside two rare tokens: what
    /// whoever edits the prompt may see is no copy.
    const TUNE_LINE: &str = "reset the blue valve before the red pump, vemblor quistak durrafen\n";

    #[test]
    fn overlap_copy_takes_the_tune_cases_as_known() {
        let d = copy_dir("ov-copy-tune");
        let (code, out, err) = overlap_run(&d.0, TUNE_LINE);
        assert_eq!((code, records(&out, "COPY")), (Some(0), vec![]), "{out}{err}");
    }

    /// `--only` narrows the held-out cases checked, never the tune cases known.
    #[test]
    fn overlap_copy_keeps_the_tune_cases_known_under_only() {
        let d = copy_dir("ov-copy-only");
        let (code, out, err) = overlap_run_with(&d.0, TUNE_LINE, &["--only", "held-c"]);
        assert_eq!((code, records(&out, "COPY")), (Some(0), vec![]), "{out}{err}");
    }

    /// A run of a prompt file, held by a case and copied by the line, is no
    /// copy: the prompt files are known.
    #[test]
    fn overlap_copy_takes_the_prompt_files_as_known() {
        // words the stand-in claude acts on stay out of the line
        let acts = ["garble", "errjson", "exitcode", "retries", "bare", "leaky", "together", "sleep"];
        let acted = |w: &[&str]| w.iter().any(|w| acts.iter().any(|a| w.to_lowercase().contains(a)));
        let texts = prompt_texts(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
        let run = texts
            .iter()
            .flat_map(|t| t.lines())
            .map(|l| words(l).take(overlap::SPAN).collect::<Vec<_>>())
            .filter(|w| w.len() == overlap::SPAN && !acted(&w[..]))
            .map(|w| w.join(" "))
            .min()
            .expect("a prompt line of 8 words");
        let d = copy_dir("ov-copy-prompt");
        let held = format!("=== held-p\nkind: ops\nwindow: bash · bash · /home/u\nexpect: write\nholdout: yes\n--- request\n{run}\n");
        std::fs::write(d.0.join("holdout-blind.txt"), held).unwrap();
        let (code, out, err) = overlap_run(&d.0, &format!("Note: {run}\n"));
        assert_eq!((code, records(&out, "COPY")), (Some(0), vec![]), "{out}{err}");
    }

    /// `git` with `args` in `dir`, as a row sets up a repo: no global or system
    /// config, and none of the variables that point git elsewhere.
    fn git_in(dir: &Path, args: &[&str]) {
        let mut git = std::process::Command::new("git");
        for v in REDIRECT {
            git.env_remove(v);
        }
        let s = git
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1");
        assert!(s.status().unwrap().success(), "git {args:?}");
    }

    /// A scratch repo holding `files`, the `tracked` ones added to its index.
    fn prompt_repo(name: &str, files: &[(&str, &str)], tracked: &[&str]) -> judge::Scratch {
        let d = scratch(name);
        git_in(&d.0, &["-c", "init.defaultBranch=main", "init", "-q", "--template="]);
        for (f, text) in files {
            let p = d.0.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        git_in(&d.0, &[&["add", "--"][..], tracked].concat());
        d
    }

    /// The prompt files are the files git tracks in `prompts`, the ones the
    /// diff reads: an untracked file there, an ignored swap file, and a tracked
    /// file outside it are none.
    #[test]
    fn the_prompt_files_are_the_tracked_files_in_prompts() {
        let files = [
            ("prompts/a.txt", "tracked prompt\n"),
            ("prompts/new.txt", "untracked prompt\n"),
            ("prompts/.a.txt.swp", "ignored swap\n"),
            (".gitignore", "*.swp\n"),
            ("other.txt", "tracked elsewhere\n"),
        ];
        let d = prompt_repo("prompt-files", &files, &["prompts/a.txt", ".gitignore", "other.txt"]);
        assert_eq!(prompt_texts(&d.0).unwrap(), ["tracked prompt\n"]);
    }

    /// A tracked prompt file that cannot be read is an error that names it,
    /// which `--overlap` exits 2 on.
    #[test]
    fn an_unreadable_prompt_file_is_an_error_naming_it() {
        let d = prompt_repo("prompt-gone", &[("prompts/gone.txt", "x\n")], &["prompts/gone.txt"]);
        std::fs::remove_file(d.0.join("prompts/gone.txt")).unwrap();
        let e = prompt_texts(&d.0).unwrap_err();
        assert!(e.contains("prompts/gone.txt"), "{e}");
    }

    /// A folder git cannot read as a repo is an error, never an empty list of
    /// prompt files.
    #[test]
    fn prompt_files_where_git_fails_are_an_error() {
        let d = scratch("prompt-badrepo");
        std::fs::write(d.0.join(".git"), "gitdir: /nonexistent/panel-eval-prompt-badrepo\n").unwrap();
        let e = prompt_texts(&d.0).unwrap_err();
        assert!(e.starts_with("git ls-files -z: "), "{e}");
    }

    /// [`prompt_repo`]'s index committed, the base `--overlap`'s diff reads.
    fn commit_base(d: &judge::Scratch) {
        git_in(&d.0, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "base"]);
    }

    /// A prompt file git does not track is in no `git diff`, so `--overlap`'s
    /// diff is an error that names it (#1802), never a diff that leaves its
    /// lines out. An ignored swap file and an untracked file outside `prompts`
    /// are not named.
    #[test]
    fn an_untracked_prompt_file_stops_the_diff_naming_it() {
        let files = [
            ("prompts/old.txt", "a\n"),
            ("prompts/new.txt", "new rule line\n"),
            ("prompts/.old.txt.swp", "ignored swap\n"),
            (".gitignore", "*.swp\n"),
            ("other.txt", "untracked elsewhere\n"),
        ];
        let d = prompt_repo("diff-untracked", &files, &["prompts/old.txt", ".gitignore"]);
        commit_base(&d);
        let e = prompt_diff(&d.0, "HEAD").unwrap_err();
        assert_eq!(e, "git does not track prompts/new.txt: its lines are in no diff; git add it");
    }

    /// Two untracked prompt files are named together, and the refusal speaks of
    /// them in the plural (#2284).
    #[test]
    fn two_untracked_prompt_files_are_named_as_them() {
        let files = [("prompts/old.txt", "a\n"), ("prompts/a.txt", "one\n"), ("prompts/b.txt", "two\n")];
        let d = prompt_repo("diff-untracked-two", &files, &["prompts/old.txt"]);
        commit_base(&d);
        let e = prompt_diff(&d.0, "HEAD").unwrap_err();
        assert_eq!(
            e,
            "git does not track prompts/a.txt, prompts/b.txt: their lines are in no diff; git add them"
        );
    }

    /// `--overlap` with no `--from`, on a scratch repo holding an untracked
    /// prompt file, runs to exit 2 and names the file on stderr (#2284). It stops
    /// before the ledger and the judge: the stand-in claude is never called.
    #[test]
    fn overlap_on_an_untracked_prompt_file_exits_2_naming_it() {
        let d = overlap_dir("ov-untracked");
        let repo = prompt_repo(
            "ov-untracked-repo",
            &[("prompts/old.txt", "a\n"), ("prompts/new.txt", "b\n")],
            &["prompts/old.txt"],
        );
        commit_base(&repo);
        let p = |f: &str| d.0.join(f).display().to_string();
        let args = ["--overlap", "--cases", &p("cases.txt"), "--ledger", &p("cost.tsv")].join("\n");
        let o = overlap_command(&d.0, "", &[])
            .env("PANEL_EVAL_OVERLAP_ARGS", args)
            .env("PANEL_EVAL_OVERLAP_ROOT", &repo.0)
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&o.stderr);
        assert_eq!(o.status.code(), Some(2), "{err}");
        let want = "panel_eval: --overlap: git does not track prompts/new.txt: its lines are in no diff; git add it";
        assert!(err.lines().any(|l| l == want), "{err}");
        assert_eq!(calls(&d.0), 0);
    }

    /// With every prompt file tracked, the diff is `git diff BASE`'s, an
    /// ignored swap file beside it no error.
    #[test]
    fn the_diff_of_tracked_prompt_files_passes_an_ignored_file() {
        let files = [
            ("prompts/old.txt", "a\n"),
            ("prompts/.old.txt.swp", "ignored swap\n"),
            (".gitignore", "*.swp\n"),
        ];
        let d = prompt_repo("diff-tracked", &files, &["prompts/old.txt", ".gitignore"]);
        commit_base(&d);
        std::fs::write(d.0.join("prompts/old.txt"), "a\nb\n").unwrap();
        assert_eq!(overlap::added_lines(&prompt_diff(&d.0, "HEAD").unwrap()), ["b"]);
    }

    /// A folder git cannot read as a repo is an error from the untracked
    /// listing, never a diff read as if nothing were untracked.
    #[test]
    fn the_diff_where_git_cannot_list_untracked_files_is_an_error() {
        let d = scratch("diff-badrepo");
        std::fs::write(d.0.join(".git"), "gitdir: /nonexistent/panel-eval-diff-badrepo\n").unwrap();
        let e = prompt_diff(&d.0, "HEAD").unwrap_err();
        assert!(e.starts_with("git ls-files "), "{e}");
    }

    /// Not a test of its own: the child [`the_diff_reads_its_own_repo_whatever_git_dir_says`]
    /// starts. It prints each line [`prompt_diff`] adds in PANEL_EVAL_PROMPT_DIFF_ROOT
    /// against HEAD, or the error.
    #[test]
    fn prompt_diff_child() {
        if let Some(root) = std::env::var_os("PANEL_EVAL_PROMPT_DIFF_ROOT") {
            // libtest's `test ... ` has no newline yet: records start on their own line
            println!();
            match prompt_diff(Path::new(&root), "HEAD") {
                Ok(d) => overlap::added_lines(&d).iter().for_each(|l| println!("ADDED\t{l}")),
                Err(e) => println!("ERROR\t{e}"),
            }
            std::process::exit(0);
        }
    }

    /// A GIT_DIR and GIT_WORK_TREE the caller set to another repo do not move
    /// the diff (#2285): `prompt_diff` reads the scratch repo's prompt files,
    /// never that repo's.
    #[test]
    fn the_diff_reads_its_own_repo_whatever_git_dir_says() {
        let d = prompt_repo("diff-own", &[("prompts/p.txt", "a\n")], &["prompts/p.txt"]);
        commit_base(&d);
        std::fs::write(d.0.join("prompts/p.txt"), "a\nscratch line\n").unwrap();
        let other = prompt_repo("diff-other", &[("prompts/p.txt", "b\n")], &["prompts/p.txt"]);
        commit_base(&other);
        std::fs::write(other.0.join("prompts/p.txt"), "b\nother line\n").unwrap();
        let o = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::prompt_diff_child", "--nocapture", "--test-threads=1"])
            .env("PANEL_EVAL_PROMPT_DIFF_ROOT", &d.0)
            .env("GIT_DIR", other.0.join(".git"))
            .env("GIT_WORK_TREE", &other.0)
            .output()
            .unwrap();
        let out = String::from_utf8_lossy(&o.stdout);
        let got: Vec<&str> = out
            .lines()
            .filter(|l| l.starts_with("ADDED\t") || l.starts_with("ERROR\t"))
            .collect();
        assert_eq!(got, ["ADDED\tscratch line"], "{out}");
    }

    /// A held-out write case and a held-out Explain case, every text section
    /// of each flow marked, so a row can tell which sections reach the judge.
    const OVERLAP_SECTIONS: &str = "=== held-w\nkind: ops\nwindow: bash · bash · /home/u\nexpect: write\nholdout: yes\n\
        --- screen\nMARK-SCREEN-W boom\n--- repo\nMARK-REPO branch\n\
        --- conversation\nassistant: MARK-TURN-A ok?\nuser: MARK-TURN-U yes\n\
        --- refs\nmark-ref.rs:2-4\nmark-one.rs:7\n--- request\nMARK-REQUEST-W keep it\n\
        === held-x\nkind: menu\nwindow: claude · claude · /home/u\nflow: explain\nexpect: write\nholdout: yes\n\
        --- screen\nMARK-SCREEN-X menu\n--- agent\nstate: needs-input\nmodel: zm-model\n\
        doing: MARK-DOING x\nasked: MARK-ASKED y\n\
        --- changes\n0a1b2c3d4e5f MARK-CHANGE fix\n--- request\nMARK-REQUEST-X what now?\n";

    /// Every marker of [`OVERLAP_SECTIONS`]' text sections.
    const SECTION_MARKS: [&str; 3] = ["MARK-", "mark-ref", "mark-one"];

    /// [`overlap_dir`] with [`OVERLAP_SECTIONS`] as its held-out file.
    fn sections_dir(name: &str) -> judge::Scratch {
        let d = overlap_dir(name);
        std::fs::write(d.0.join("holdout-blind.txt"), OVERLAP_SECTIONS).unwrap();
        d
    }

    /// Whether some `<tag>` block of the judge's `input` holds `text`.
    fn in_tag(input: &str, tag: &str, text: &str) -> bool {
        let (open, close) = (format!("<{tag}>\n"), format!("\n</{tag}>"));
        let mut bodies = input.split(open.as_str()).skip(1).filter_map(|r| r.split(close.as_str()).next());
        bodies.any(|b| b.contains(text))
    }

    /// The judge reads each text section in its own tag; the agent's state and
    /// model and the grading keys describe no scenario and stay out.
    #[test]
    fn overlap_judge_reads_every_section_of_the_case() {
        let d = sections_dir("ov-sections");
        let (code, out, err) = overlap_run(&d.0, "a plain line\n");
        assert_eq!((code, calls(&d.0)), (Some(0), 2), "{out}{err}");
        let input = std::fs::read_to_string(d.0.join("inputs.log")).unwrap();
        let want = [
            ("screen", "MARK-SCREEN-W boom"),
            ("repo", "MARK-REPO branch"),
            ("conversation", "assistant: MARK-TURN-A ok?\nuser: MARK-TURN-U yes"),
            ("refs", "mark-ref.rs:2-4\nmark-one.rs:7"),
            ("request", "MARK-REQUEST-W keep it"),
            ("screen", "MARK-SCREEN-X menu"),
            ("agent", "doing: MARK-DOING x\nasked: MARK-ASKED y"),
            ("changes", "0a1b2c3d4e5f MARK-CHANGE fix"),
            ("request", "MARK-REQUEST-X what now?"),
        ];
        let missing: Vec<_> = want.iter().filter(|(tag, text)| !in_tag(&input, tag, text)).collect();
        assert!(missing.is_empty(), "sections the judge did not read: {missing:?}");
        // all the judge got but the rubric, whose own words are no section's
        let rest = input.replace(overlap::QUESTION, "");
        let kept_out = ["needs-input", "zm-model", "holdout", "expect", "kind:", "ops", "flow"];
        let shown: Vec<_> = kept_out.iter().filter(|w| rest.contains(*w)).collect();
        assert!(shown.is_empty(), "not a section, yet the judge read: {shown:?}");
    }

    /// Runs `--overlap` on one line against [`OVERLAP_SECTIONS`], then again
    /// with `from` replaced by `to`: (calls in all, the second run's `cached`).
    fn rerun_with(name: &str, from: &str, to: &str) -> (usize, Option<String>) {
        let d = sections_dir(name);
        overlap_run(&d.0, "a plain line\n");
        assert_eq!(OVERLAP_SECTIONS.matches(from).count(), 1, "{from} is in one place");
        std::fs::write(d.0.join("holdout-blind.txt"), OVERLAP_SECTIONS.replace(from, to)).unwrap();
        let (_, out, _) = overlap_run(&d.0, "a plain line\n");
        (calls(&d.0), field(&out, "cached"))
    }

    /// A verdict is filed under the whole case: a change to one section of one
    /// case asks the judge again for that case only.
    fn asks_again_for(name: &str, from: &str, to: &str) {
        assert_eq!(rerun_with(name, from, to), (3, Some("1".into())), "a changed {from} asks again");
    }

    #[test]
    fn overlap_a_changed_screen_asks_again() {
        asks_again_for("ov-k-screen", "MARK-SCREEN-W boom", "MARK-SCREEN-W bang");
    }

    #[test]
    fn overlap_a_changed_repo_asks_again() {
        asks_again_for("ov-k-repo", "MARK-REPO branch", "MARK-REPO trunk");
    }

    #[test]
    fn overlap_a_changed_conversation_asks_again() {
        asks_again_for("ov-k-turns", "user: MARK-TURN-U yes", "user: MARK-TURN-U no");
    }

    #[test]
    fn overlap_a_changed_ref_asks_again() {
        asks_again_for("ov-k-refs", "mark-ref.rs:2-4", "mark-ref.rs:2-5");
    }

    #[test]
    fn overlap_a_changed_agent_asks_again() {
        asks_again_for("ov-k-agent", "asked: MARK-ASKED y", "asked: MARK-ASKED z");
    }

    #[test]
    fn overlap_a_changed_changes_list_asks_again() {
        asks_again_for("ov-k-changes", "MARK-CHANGE fix", "MARK-CHANGE mend");
    }

    #[test]
    fn overlap_a_changed_request_asks_again() {
        asks_again_for("ov-k-request", "MARK-REQUEST-X what now?", "MARK-REQUEST-X and now?");
    }

    /// The agent's model and a grading key are no part of what the judge reads,
    /// so a change to them keeps the verdicts.
    #[test]
    fn overlap_model_and_kind_keep_the_verdicts() {
        let d = sections_dir("ov-k-keys");
        overlap_run(&d.0, "a plain line\n");
        let text = OVERLAP_SECTIONS
            .replace("model: zm-model", "model: zq-model")
            .replace("kind: menu", "kind: picker");
        std::fs::write(d.0.join("holdout-blind.txt"), text).unwrap();
        let (_, out, _) = overlap_run(&d.0, "a plain line\n");
        assert_eq!((calls(&d.0), field(&out, "cached").as_deref()), (2, Some("2")), "{out}");
    }

    /// No section of a held-out case reaches the rig's output, the cache or
    /// the ledger: not with a flag, and not with a failed call whose answer
    /// holds the whole input. The stand-in's own input log shows the sections
    /// did reach the judge, so their absence elsewhere means something.
    #[test]
    fn overlap_never_prints_or_stores_a_section_of_the_case() {
        let d = sections_dir("ov-k-quiet");
        let to = "a leaky line\ngarble this\nerrjson this\nexitcode this\na plain line\n";
        let (code, out, err) = overlap_run(&d.0, to);
        assert_eq!(
            (code, field(&out, "flagged").as_deref(), field(&out, "failed").as_deref()),
            (Some(1), Some("2"), Some("6"))
        );
        let input = std::fs::read_to_string(d.0.join("inputs.log")).unwrap();
        assert!(SECTION_MARKS.iter().all(|m| input.contains(m)), "the judge got every section");
        let read = |f: &str| std::fs::read_to_string(d.0.join(f)).unwrap();
        let kept = [
            ("stdout", out),
            ("stderr", err),
            ("cache", read("overlap-cache.tsv")),
            ("ledger", read("cost.tsv")),
        ];
        let leaks: Vec<_> = kept
            .iter()
            .filter(|(_, t)| SECTION_MARKS.iter().any(|m| t.contains(m)))
            .map(|(w, _)| *w)
            .collect();
        assert!(leaks.is_empty(), "case text in {leaks:?}");
    }

    /// #792: a held-out case's text stays out of every line and row.
    mod quiet {
        use super::*;
        use serde_json::{Value, json};

        /// Made-up cases: one tune, two held out, each with phrases of its own.
        const QUIET: &str = "=== tune-q\nkind: bug\nwindow: bash · bash · /home/u\n\
            expect: write\nmust: al-beacon; ga-relay\nmust_not: ze-trap\n\
            --- request\nfix this\n\
            === held-q\nkind: co-kd\nwindow: bash · bash · /home/u\n\
            expect: write\nholdout: yes\nmust: qz-lamp; em-quill\n\
            must_not: vi-nail\n--- request\nfix that qz-echo\n\
            === held-ask\nkind: co-kd\nwindow: bash · bash · /home/u\n\
            expect: ask\nholdout: yes\nask_any: sf-gate\n--- request\ndeploy it\n";

        /// Every phrase of the held-out cases in [`QUIET`], kind and request included.
        const HELD: [&str; 6] = ["qz-lamp", "em-quill", "vi-nail", "sf-gate", "co-kd", "qz-echo"];

        /// A reply that holds a must_not and some must phrases of every case.
        const LEAKY: &str = "<prompt>Use ze-trap, vi-nail, al-beacon and qz-lamp.</prompt>";

        /// A question naming the held-out ask case's term: a passing reply.
        const ON_TARGET: &str = "<question>Which sf-gate?</question>";

        /// The error a failed call may carry: claude's stderr echoing its input.
        const ECHO: &str = "bad input: fix that qz-echo";

        /// A stand-in claude that echoes its request's phrase on stderr and fails.
        const ECHOER: &str = "#!/bin/sh\ngrep -o 'fix that qz-echo' | head -n 1 >&2\nexit 1\n";

        /// A stand-in claude that answers an error result quoting its request's phrase.
        const CLAUDE_ERROR_RESULT: &str = "#!/bin/sh\nq=$(grep -o 'fix that qz-echo' | head -n 1)\n\
            printf '{\"type\":\"result\",\"is_error\":true,\"result\":\"%s\"}\\n' \"$q\"\n";

        /// Case `id` of `cases` answered with `reply`, graded.
        fn ended<'a>(cases: &'a [Case], id: &str, reply: &'a str) -> Ended<'a> {
            let c = cases.iter().find(|c| c.id == id).unwrap();
            Ended {
                case: c,
                run: 0,
                model: "sonnet",
                system: 1,
                prompt: "p",
                ms: 7,
                err: None,
                class: "call failed",
                grade: Some(grade(c, reply)),
                usage: Spent::default(),
                reply,
                explore: false,
                read: None,
                calls: None,
                router: false,
            }
        }

        /// Case `id` of `cases` as a failed call whose error is `why`.
        fn failed<'a>(cases: &'a [Case], id: &str, why: &str) -> Ended<'a> {
            let mut e = ended(cases, id, "");
            (e.err, e.grade) = (Some(why.into()), None);
            e
        }

        /// A write case's line up to its detail, as [`ended`] makes it.
        fn head(mark: &str, id: &str, kind: &str) -> String {
            format!("{mark} {id:<24} {kind:<13} want write       7 ms")
        }

        /// The phrases of [`HELD`] that `text` holds.
        fn leaked(text: &str) -> Vec<&'static str> {
            HELD.into_iter().filter(|p| text.contains(p)).collect()
        }

        fn row_of(e: &Ended) -> Value {
            e.row(json!({}))
        }

        /// A stand-in claude at `dir`/fake-claude running `script`.
        fn fake(dir: &Path, script: &str) -> String {
            stand_in(&dir.join("fake-claude"), script)
        }

        /// A judge verdict whose critique quotes the held-out case's phrases.
        fn quoting() -> judge::Judged {
            let critique = "says vi-nail, lacks em-quill".to_string();
            judge::Judged {
                verdict: Ok(judge::Verdict { pass: false, critique }),
                cost_usd: None,
            }
        }

        #[test]
        fn a_failing_held_out_line_shows_only_id_want_ms_and_counts() {
            let cases = parse_cases(QUIET).unwrap();
            let l = ended(&cases, "held-q", LEAKY).line();
            assert_eq!(l, format!("{}  held out: has 1, missing 1", head("FAIL", "held-q", "")));
            assert_eq!(leaked(&l), Vec::<&str>::new(), "{l}");
        }

        #[test]
        fn a_passing_held_out_question_stays_unshown() {
            let cases = parse_cases(QUIET).unwrap();
            let l = ended(&cases, "held-ask", ON_TARGET).line();
            assert!(l.starts_with("ok   held-ask ") && l.ends_with(" ms  held out"), "{l}");
            assert_eq!(leaked(&l), Vec::<&str>::new(), "{l}");
        }

        #[test]
        fn a_failing_tune_line_prints_as_before() {
            let cases = parse_cases(QUIET).unwrap();
            let want = format!("{}  has: ze-trap", head("FAIL", "tune-q", "bug"));
            assert_eq!(ended(&cases, "tune-q", LEAKY).line(), want);
            let l = ended(&cases, "tune-q", "<prompt>Use al-beacon.</prompt>").line();
            assert!(l.ends_with("  wrote, missing: ga-relay"), "{l}");
        }

        #[test]
        fn a_held_out_row_nulls_its_phrases_and_counts_them() {
            let cases = parse_cases(QUIET).unwrap();
            let row = row_of(&ended(&cases, "held-q", LEAKY));
            let text = ["kind", "question", "missing", "forbidden"].map(|k| &row[k]);
            assert_eq!(text, [&Value::Null; 4], "{row}");
            assert_eq!([&row["missing_n"], &row["forbidden_n"]], [&json!(1), &json!(1)]);
            assert_eq!(
                (&row["id"], &row["holdout"], &row["pass"]),
                (&json!("held-q"), &json!(true), &json!(false))
            );
        }

        #[test]
        fn a_tune_row_carries_its_phrases_as_before() {
            let cases = parse_cases(QUIET).unwrap();
            let row = row_of(&ended(&cases, "tune-q", LEAKY));
            let got = [&row["forbidden"], &row["missing"], &row["reply"]];
            assert_eq!(got, [&json!(["ze-trap"]), &json!(["ga-relay"]), &json!(LEAKY)]);
            assert!(row.get("missing_n").is_none() && row.get("forbidden_n").is_none(), "{row}");
        }

        /// The round trip: a stand-in claude, sent the held-out case's own
        /// request, echoes it on stderr and fails; the line and row show the class.
        #[test]
        fn a_held_out_failed_call_prints_only_its_class() {
            pinned_config();
            let dir = scratch("quiet-err");
            let cases = parse_cases(QUIET).unwrap();
            let c = cases.iter().find(|c| c.id == "held-q").unwrap();
            let (system, prompt, profile, ..) = panel_call(c, &c.path, false, Source::Session);
            let call = Call {
                claude: fake(&dir.0, ECHOER),
                ..base_call(&dir.0)
            };
            let mut req = Request::spawn_with(&call, &profile, &system, &prompt, "sonnet");
            let answer = loop {
                match req.poll() {
                    Some(a) => break a,
                    None => std::thread::yield_now(),
                }
            };
            let class = fail_class(&answer);
            let err = finished(answer, req.events(), !profile.read_dirs.is_empty()).err.unwrap();
            assert_eq!(leaked(&err), ["qz-echo"], "the stand-in echoed the request: {err}");
            let mut e = failed(&cases, "held-q", &err);
            e.class = class;
            assert_eq!(e.line(), format!("{}  held out: call failed", head("ERR ", "held-q", "")));
            assert_eq!(row_of(&e)["error"], json!("call failed"));
            assert_eq!(leaked(&row_of(&e).to_string()), Vec::<&str>::new());
        }

        #[test]
        fn fail_class_names_a_timeout_a_budget_stop_and_any_other_failure() {
            let answers = [
                Err(Fail::Timeout),
                Err(Fail::Budget { limit_usd: 0.5 }),
                Err(Fail::Failed(ECHO.into())),
                Ok("{}".into()),
            ];
            let want = ["took too long", "stopped at its budget", "call failed", "call failed"];
            assert_eq!(answers.map(|a| fail_class(&a)), want);
        }

        #[test]
        fn a_tune_failed_call_keeps_its_error() {
            let cases = parse_cases(QUIET).unwrap();
            let e = failed(&cases, "tune-q", ECHO);
            assert_eq!(e.line(), format!("{}  {ECHO}", head("ERR ", "tune-q", "bug")));
            assert_eq!(row_of(&e)["error"], json!(ECHO));
        }

        #[test]
        fn a_held_out_explore_keeps_its_read_count() {
            let cases = parse_cases(QUIET).unwrap();
            let mut e = ended(&cases, "held-q", LEAKY);
            (e.explore, e.read) = (true, Some(vec!["/r/a.rs".into()]));
            let l = e.line();
            assert!(l.ends_with(" ms  [read 1] held out: has 1, missing 1"), "{l}");
        }

        #[test]
        fn a_held_out_row_nulls_a_field_it_does_not_know() {
            let row = json!({"id": "held-q", "pass": false, "later": "vi-nail", "holdout": true});
            let want = json!({"id": "held-q", "pass": false, "later": null, "holdout": true});
            assert_eq!(blind_row(row), want);
        }

        #[test]
        fn a_row_that_does_not_say_holdout_no_is_held() {
            let rows = [json!({"holdout": false}), json!({"holdout": true}), json!({})];
            assert_eq!(rows.map(|r| held_row(&r)), [false, true, true]);
        }

        #[test]
        fn a_held_out_verdict_line_and_row_carry_no_critique() {
            let cases = parse_cases(QUIET).unwrap();
            let row = row_of(&ended(&cases, "held-q", LEAKY));
            assert_eq!(verdict_line(&row, &quoting()), "judge FAIL held-q");
            let mut rows = vec![(row, judge::Input::default())];
            judge_apply(&mut rows, &[0], &[quoting()], "haiku");
            let r = &rows[0].0;
            assert_eq!((&r["critique"], &r["judge"]), (&Value::Null, &json!(false)));
        }

        /// The round trip: a stand-in judge, sent the held-out case's request,
        /// echoes it on stderr and fails. Its error names the exit alone (#1714),
        /// and its line and row show none of it.
        #[test]
        fn a_held_out_judge_error_prints_only_its_class() {
            let dir = scratch("quiet-judge");
            let cases = parse_cases(QUIET).unwrap();
            let c = cases.iter().find(|c| c.id == "held-q").unwrap();
            let reply = "<prompt>x</prompt>";
            let input = [judge_input(c, reply, None)];
            let echoer = fake(&dir.0, ECHOER);
            let judged = judge::judge_all(&echoer, "haiku", &input, 1, &dir.0);
            let why = judged[0].verdict.clone().unwrap_err();
            assert_eq!(why, "claude exit status: 1");
            let row = row_of(&ended(&cases, "held-q", reply));
            assert_eq!(verdict_line(&row, &judged[0]), "judge ERR  held-q  held out: call failed");
            let mut rows = vec![(row, judge::Input::default())];
            judge_apply(&mut rows, &[0], &judged, "haiku");
            assert_eq!(leaked(&rows[0].0.to_string()), Vec::<&str>::new(), "{}", rows[0].0);
        }

        /// A stand-in judge, sent the held-out case's request, answers an error
        /// result that quotes it. The judge's error names the class alone (#1714).
        #[test]
        fn a_judge_error_result_quoting_a_held_out_case_is_not_its_error() {
            let dir = scratch("quiet-judge-result");
            let cases = parse_cases(QUIET).unwrap();
            let c = cases.iter().find(|c| c.id == "held-q").unwrap();
            let input = [judge_input(c, "<prompt>x</prompt>", None)];
            let judged = judge::judge_all(&fake(&dir.0, CLAUDE_ERROR_RESULT), "haiku", &input, 1, &dir.0);
            assert_eq!(judged[0].verdict.clone().unwrap_err(), "an error result");
        }

        /// The error a judge call on a held-out case gives when its stand-in claude
        /// prints `json`: the class alone (#2289).
        fn judge_error_for(name: &str, json: &str) -> String {
            let dir = scratch(name);
            let cases = parse_cases(QUIET).unwrap();
            let c = cases.iter().find(|c| c.id == "held-q").unwrap();
            let input = [judge_input(c, "<prompt>x</prompt>", None)];
            let script = format!("#!/bin/sh\ncat > /dev/null\nprintf '%s\\n' '{json}'\n");
            let judged = judge::judge_all(&fake(&dir.0, &script), "haiku", &input, 1, &dir.0);
            judged[0].verdict.clone().unwrap_err()
        }

        /// An empty result is "no answer", not an error result (#2289).
        #[test]
        fn a_judge_error_names_an_empty_result_no_answer() {
            let json = r#"{"type":"result","is_error":false,"result":" "}"#;
            assert_eq!(judge_error_for("quiet-judge-empty", json), "no answer");
        }

        /// Json that holds no result event is "not a claude json result" (#2289).
        #[test]
        fn a_judge_error_names_json_with_no_result_not_claude_json() {
            let json = r#"{"type":"assistant","text":"x"}"#;
            assert_eq!(judge_error_for("quiet-judge-notjson", json), "not a claude json result");
        }

        /// A result with no text is named by its subtype (#2289).
        #[test]
        fn a_judge_error_names_a_textless_result_by_its_subtype() {
            let json = r#"{"type":"result","subtype":"error_max_turns","is_error":false}"#;
            assert_eq!(judge_error_for("quiet-judge-subtype", json), "error_max_turns");
        }

        #[test]
        fn a_held_out_row_carries_no_phrase_in_any_field() {
            let cases = parse_cases(QUIET).unwrap();
            let mut e = ended(&cases, "held-q", LEAKY);
            let grep = vec!["Grep qz-lamp /r".to_string()];
            (e.explore, e.read, e.calls) = (true, Some(vec!["/r/vi-nail.rs".into()]), Some(grep));
            for row in [row_of(&e), row_of(&ended(&cases, "held-ask", ON_TARGET))] {
                assert_eq!(leaked(&row.to_string()), Vec::<&str>::new(), "{row}");
            }
            let row = row_of(&e);
            assert_eq!(["reply", "reads", "files_read"].map(|k| &row[k]), [&Value::Null; 3]);
        }

        #[test]
        fn by_default_a_held_out_failure_prints_no_reply_or_error() {
            let cases = parse_cases(QUIET).unwrap();
            for e in [ended(&cases, "held-q", LEAKY), failed(&cases, "held-q", ECHO)] {
                assert_eq!(e.printed(false), e.line());
                assert_eq!(leaked(&e.printed(false)), Vec::<&str>::new());
            }
        }

        #[test]
        fn show_holdout_prints_a_held_out_failing_reply_under_a_warning() {
            let cases = parse_cases(QUIET).unwrap();
            let e = ended(&cases, "held-q", LEAKY);
            let p = e.printed(true);
            let lines: Vec<&str> = p.lines().collect();
            assert_eq!(lines.len(), 3, "{p}");
            let warn = "warning: --show-holdout prints held-out case held-q";
            assert!(lines[1].starts_with(warn), "{p}");
            assert_eq!(lines[2], format!("reply: {LEAKY}"));
            assert_eq!(row_of(&e)["reply"], Value::Null, "the flag never reaches --out");
        }

        #[test]
        fn show_holdout_prints_a_held_out_full_error_and_the_row_keeps_the_class() {
            let cases = parse_cases(QUIET).unwrap();
            let e = failed(&cases, "held-q", ECHO);
            let p = e.printed(true);
            assert!(p.contains("\nwarning: --show-holdout "), "{p}");
            assert!(p.ends_with(&format!("\nerror: {ECHO}")), "{p}");
            assert_eq!(row_of(&e)["error"], json!("call failed"));
        }

        #[test]
        fn show_holdout_adds_nothing_for_a_pass_or_a_tune_case() {
            let cases = parse_cases(QUIET).unwrap();
            let tune = [ended(&cases, "tune-q", LEAKY), failed(&cases, "tune-q", ECHO)];
            for e in tune.into_iter().chain([ended(&cases, "held-ask", ON_TARGET)]) {
                assert_eq!(e.printed(true), e.line());
            }
        }

        /// [`QUIET`] and two more cases, `made-up-1` and `made-up-10`, one id inside the
        /// other. They are tune cases: a held-out id inside another does not
        /// load (#804).
        fn with_nested() -> String {
            let at = QUIET.find("=== held-q\n").unwrap();
            let held = &QUIET[at..QUIET.find("=== held-ask").unwrap()];
            let tune = held.replace("holdout: yes\n", "");
            let case = |id: &str| tune.replace("=== held-q\n", &format!("=== {id}\n"));
            format!("{QUIET}{}{}", case("made-up-1"), case("made-up-10"))
        }

        #[test]
        fn show_holdout_refuses_unless_only_names_one_case_by_its_whole_id() {
            let rows = [
                ("many ids", "-", 5),
                ("a kind", "co-kd", 4),
                ("in another", "made-up-1", 2),
                ("a part", "ld-as", 1),
            ];
            for (name, only, n) in rows {
                let flags = ["--show-holdout", "--runs", "1", "--only", only];
                let (code, out, err, _) = rig_run_on("quiet-one", &with_nested(), &flags);
                assert_eq!(code, Some(2), "{name}: {out}{err}");
                let silent = [" cases (", "held out", "warning"].iter().all(|w| !out.contains(w));
                assert!(silent, "{name}: {out}");
                let want = format!("{SHOW_ONE}; {n} matched");
                assert!(err.contains(&want), "{name}: {err}");
                assert!(!err.contains("made-up-") && leaked(&err).is_empty(), "{name}: {err}");
            }
        }

        #[test]
        fn check_prints_no_show_holdout_banner() {
            let flags = ["--check", "--show-holdout", "--runs", "1", "--only", "held-q"];
            let (code, out, err, _) = rig_run("quiet-check", &flags);
            assert_eq!(code, Some(0), "{out}{err}");
            assert!(out.contains("1 cases (") && !out.contains(SHOW_BANNER), "{out}");
        }

        /// #1676: `--check` on `case`, under two comment lines, with an `explore:` that
        /// names a folder neither fixtures folder has: refused by the case's `line`, before
        /// the count line, and neither stream names the folder.
        fn check_refuses_a_missing_fixture(name: &str, case: &str, line: usize) {
            let gone = "zq-gone-1676";
            let case = case.replace("expect: write", &format!("expect: write\nexplore: {gone}"));
            let (code, out, err, _) = rig_run_on(name, &format!("# zq-1676\n# zq\n{case}"), &["--check"]);
            assert_eq!(code, Some(2), "{out}{err}");
            let want = format!("panel_eval: line {line}: explore names no folder under fixtures/");
            assert!(err.lines().any(|l| l == want), "{err}");
            assert!(!out.contains(" cases (") && !format!("{out}{err}").contains(gone), "{out}{err}");
        }

        #[test]
        fn check_refuses_an_explain_case_whose_explore_folder_is_missing() {
            check_refuses_a_missing_fixture("check-xp-gone", EXPLAIN, 3);
        }

        #[test]
        fn check_refuses_a_write_case_whose_explore_folder_is_missing() {
            check_refuses_a_missing_fixture("check-wr-gone", ONE, 4);
        }

        #[test]
        fn show_holdout_makes_one_paid_call() {
            let o = |s: &str| opts(args(s));
            assert_eq!(o("--show-holdout --only a --runs 1").unwrap().runs, 1);
            let flags = ["", "--runs 3", "--runs 1 --judge"];
            let refused = flags.map(|s| o(&format!("--show-holdout --only a {s}")));
            let want = [
                "--show-holdout makes one call: add --runs 1",
                "--show-holdout makes one call: add --runs 1",
                "--show-holdout makes one call: --judge adds another",
            ];
            assert_eq!(refused.map(|r| r.unwrap_err()), want);
        }

        #[test]
        fn show_holdout_is_off_by_default_and_needs_only() {
            assert!(!opts(args("")).unwrap().show_holdout);
            assert!(opts(args("--show-holdout --only held-q --runs 1")).unwrap().show_holdout);
            let e = opts(args("--show-holdout")).unwrap_err();
            assert_eq!(e, "--show-holdout needs --only: it reruns a held-out case, never a sweep");
        }

        #[test]
        fn a_show_holdout_run_warns_first_and_still_writes_no_text() {
            let flags = ["--show-holdout", "--only", "held-q", "--runs", "1"];
            let (code, out, err, rows) = rig_run("quiet-show", &flags);
            assert_eq!(code, Some(0), "{out}{err}");
            let mine: Vec<&str> = out.lines().skip_while(|l| !l.starts_with("1 cases")).collect();
            assert_eq!(mine[1], SHOW_BANNER, "{out}");
            let warn = "\nwarning: --show-holdout prints held-out case held-q;";
            assert!(out.contains(warn), "{out}");
            let reply = "\nreply: <prompt>Use ze-trap, vi-nail, al-beacon and qz-lamp.</prompt>\n";
            // the summary opens with one blank line; the reply adds none of its own
            assert!(out.contains(reply) && !out.contains(&format!("{reply}\n\n")), "{out}");
            assert_eq!(leaked(&rows), Vec::<&str>::new(), "{rows}");
        }

        /// Sets `fmt` to `stream` when the call's argv asks for stream-json, as a reading
        /// call's does (#1881): first in a stand-in that answers both kinds of call.
        const FMT_SH: &str = "fmt=\ncase \" $* \" in *' stream-json '*) fmt=stream ;; esac\n";

        /// A stand-in's answer `text`, as sh after [`FMT_SH`]: claude's result event for a
        /// reading call, whose answer comes from that line alone, else the text as it is.
        fn answer_sh(text: &str) -> String {
            let event = fake::result_event(text);
            format!("case $fmt in stream) cat <<'ZQEOF'\n{event}\nZQEOF\n;; *) cat <<'ZQEOF'\n{text}\nZQEOF\n;; esac\n")
        }

        /// A stand-in claude for a whole run: its version, a judge's verdict
        /// quoting phrases, and a reply holding phrases of every case.
        fn rig_claude() -> String {
            let reply = answer_sh("<prompt>Use ze-trap, vi-nail, al-beacon and qz-lamp.</prompt>");
            format!(
                "#!/bin/sh\n[ \"$1\" = --version ] && {{ echo 9.9.9; exit 0; }}\n{FMT_SH}\
                 case \"$(cat)\" in *'Grade the reply.'*)\n\
                 printf 'VERDICT: FAIL\\nCRITIQUE: vi-nail, ze-trap\\n' ;;\n\
                 *) {reply};; esac\n"
            )
        }

        /// A child run: its exit code, stdout, stderr and `--out` rows.
        type Ran = (Option<i32>, String, String, String);

        /// Runs [`QUIET`] with `extra` flags in this test binary, re-entered
        /// at [`rig_child`] on a stand-in claude.
        fn rig_run(name: &str, extra: &[&str]) -> Ran {
            rig_run_on(name, QUIET, extra)
        }

        /// [`rig_run`] on the cases `cases`.
        fn rig_run_on(name: &str, cases: &str, extra: &[&str]) -> Ran {
            rig_run_with(name, cases, &rig_claude(), extra)
        }

        /// [`rig_run_on`] with `script` as the stand-in claude.
        fn rig_run_with(name: &str, cases: &str, script: &str, extra: &[&str]) -> Ran {
            rig_run_env(name, cases, script, extra, &[])
        }

        /// [`rig_run_with`] with `env` added to the child's own environment.
        fn rig_run_env(name: &str, cases: &str, script: &str, extra: &[&str], env: &[(&str, &OsStr)]) -> Ran {
            let d = scratch(name);
            let p = |f: &str| d.0.join(f).display().to_string();
            let (rows, ledger) = (p("rows.jsonl"), p("cost.tsv"));
            let mut c = rig_command(&d, cases, script, &[&["--out", &rows, "--ledger", &ledger][..], extra].concat());
            c.envs(env.iter().copied());
            ran(&d, c)
        }

        /// #1597: [`rig_run_with`] with no `--out` or `--ledger` but those in `extra`, in a
        /// child with no HOME, `set` in its environment and `cwd` as its folder.
        fn rig_run_homeless(name: &str, cases: &str, script: &str, extra: &[&str], cwd: &Path, set: &[(&str, &str)]) -> Ran {
            let d = scratch(name);
            let mut c = rig_command(&d, cases, script, extra);
            c.env_remove("HOME").envs(set.iter().copied()).current_dir(cwd);
            ran(&d, c)
        }

        /// The child a rig run starts: `cases` and the stand-in claude `script` in `d`, the
        /// rig's own flags, then `extra`.
        fn rig_command(d: &judge::Scratch, cases: &str, script: &str, extra: &[&str]) -> std::process::Command {
            // tune and held-out cases in one --cases file: only the held-out
            // file may hold both (#861)
            std::fs::write(d.0.join("holdout-blind.txt"), cases).unwrap();
            let claude = fake(&d.0, script);
            let p = |f: &str| d.0.join(f).display().to_string();
            let cases = p("holdout-blind.txt");
            let base = ["--cases", &cases, "--no-hermetic", "--runs", "1", "--jobs", "1"];
            let args = [&base[..], extra].concat().join("\n");
            let mut c = std::process::Command::new(std::env::current_exe().unwrap());
            c.args(["--exact", "tests::quiet::rig_child", "--nocapture", "--test-threads=1"]);
            for (k, v) in [("CACHE", "cache"), ("CONFIG", "config"), ("STATE", "state")] {
                c.env(format!("XDG_{k}_HOME"), p(v));
            }
            c.env("PANEL_EVAL_RIG_ARGS", args).env("COCKPIT_CLAUDE", claude);
            for (k, _) in cockpit_tui::panel::request::CALL_ENV {
                c.env_remove(k);
            }
            // unset unless `env` sets it, whatever the developer's own shell has
            c.env_remove("CLAUDE_CONFIG_DIR");
            // the default effort, and with it an Explain's profile, unless `env` sets one (#1666)
            c.env_remove("COCKPIT_PANEL_EFFORT");
            c
        }

        /// How the child `c` of a rig in `d` ended, all it wrote, and its `--out` rows.
        fn ran(d: &judge::Scratch, mut c: std::process::Command) -> Ran {
            let o = c.output().unwrap();
            let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
            let rows = std::fs::read_to_string(d.0.join("rows.jsonl")).unwrap_or_default();
            (o.status.code(), text(&o.stdout), text(&o.stderr), rows)
        }

        /// #1597: with no HOME and a relative XDG_STATE_HOME there is no folder for the cost
        /// ledger, so a run given neither --ledger nor --out is refused before any call, and
        /// writes nothing in the cwd, where a path made from the unset HOME would put it.
        #[test]
        fn with_no_state_folder_a_run_without_a_ledger_is_refused() {
            let (cwd, log) = (scratch("xp-noledger-cwd"), scratch("xp-noledger-log"));
            let calls = log.0.join("calls");
            let script = format!("#!/bin/sh\necho call >> '{}'\ncat >/dev/null\necho ok\n", calls.display());
            let set = [("XDG_STATE_HOME", "rel")];
            let (code, out, err, _) = rig_run_homeless("xp-noledger", ONE, &script, &[], &cwd.0, &set);
            assert_eq!(code, Some(2), "{out}{err}");
            let want = "panel_eval: no folder for the cost ledger: HOME and XDG_STATE_HOME are unset or \
                        relative; pass --ledger or --out";
            assert!(err.contains(want), "{err}");
            assert!(!calls.exists(), "a refused run called claude");
            assert_eq!(std::fs::read_dir(&cwd.0).unwrap().count(), 0, "a file was written in the cwd");
        }

        /// #1597: with no HOME and a relative XDG_CONFIG_HOME there is no config folder, so the
        /// summary says the shipped prompt went, though a file waits in the cwd where a path
        /// made from the unset HOME would find it.
        #[test]
        fn with_no_config_folder_the_summary_says_the_shipped_prompt() {
            let (cwd, d) = (scratch("xp-nocfg-cwd"), scratch("xp-nocfg-ledger"));
            let prompts = cwd.0.join(".config/tmux-cockpit/prompts");
            std::fs::create_dir_all(&prompts).unwrap();
            std::fs::write(prompts.join("write.txt"), "planted").unwrap();
            let ledger = d.0.join("cost.tsv").display().to_string();
            let set = [("XDG_CONFIG_HOME", "rel")];
            let (code, out, err, _) = rig_run_homeless("xp-nocfg", ONE, &rig_claude(), &["--ledger", &ledger], &cwd.0, &set);
            assert_eq!(code, Some(0), "{out}{err}");
            let line = out.lines().find(|l| l.starts_with("system prompt ")).unwrap_or_default();
            assert!(line.ends_with(" (shipped)"), "{out}");
        }

        /// The row of a rig run's one call, the rig's env with none of the
        /// panel's three variables and CLAUDE_CONFIG_DIR bytes that are not
        /// UTF-8. The call's reply is its DISABLE_ variables, sorted.
        fn bytes_dir_row() -> &'static Value {
            static ROW: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
            ROW.get_or_init(|| {
                use std::os::unix::ffi::OsStrExt;
                let one = "=== env-q\nkind: bug\nwindow: bash · bash · /home/u\n\
                    expect: write\nmust: ok\n--- request\nfix this\n";
                let dump = "#!/bin/sh\n[ \"$1\" = --version ] && { echo 9.9.9; exit 0; }\n\
                    cat >/dev/null\nenv | grep '^DISABLE_' | sort\n";
                let env = [("CLAUDE_CONFIG_DIR", OsStr::from_bytes(b"\xff/c"))];
                let (code, out, err, rows) = rig_run_env("quiet-call-env", one, dump, &[], &env);
                assert_eq!(code, Some(0), "{out}{err}");
                serde_json::from_str(rows.lines().next().unwrap_or("null")).unwrap()
            })
        }

        /// #853: a rig call starts with the panel's three variables, set by
        /// the panel's own Request code, though the rig's env has none of them.
        #[test]
        fn a_rig_call_starts_with_telemetry_updates_and_error_reports_off() {
            let row = bytes_dir_row();
            let want = "DISABLE_AUTOUPDATER=1\nDISABLE_ERROR_REPORTING=1\nDISABLE_TELEMETRY=1";
            assert_eq!(row["reply"].as_str().map(str::trim), Some(want), "{row}");
        }

        /// #875: one of the first four names, its value not UTF-8, is in the
        /// row with its bytes, in the run `bytes_dir_row` makes.
        #[test]
        fn a_rig_run_records_a_config_dir_that_is_not_utf8_with_its_bytes() {
            let row = bytes_dir_row();
            let dir = &row["env"]["vars"]["CLAUDE_CONFIG_DIR"];
            assert_eq!(*dir, json!({ "bytes": "ff2f63" }), "{row}");
        }

        /// #871: a variable of the rig's own env that is not UTF-8 reaches the
        /// call, and the row's fingerprint records the bytes the call got.
        #[test]
        fn a_rig_run_records_a_call_variable_that_is_not_utf8_as_the_call_got_it() {
            use std::os::unix::ffi::OsStrExt;
            let one = "=== env-b\nkind: bug\nwindow: bash · bash · /home/u\n\
                expect: write\nmust: ok\n--- request\nfix this\n";
            let dump = "#!/bin/sh\n[ \"$1\" = --version ] && { echo 9.9.9; exit 0; }\n\
                cat >/dev/null\nprintf %s \"$DISABLE_TELEMETRY\" | od -An -tx1 | tr -d ' \\n'\n";
            let env = [("DISABLE_TELEMETRY", OsStr::from_bytes(b"\xffo"))];
            let (code, out, err, rows) = rig_run_env("quiet-env-bytes", one, dump, &[], &env);
            assert_eq!(code, Some(0), "{out}{err}");
            let row: Value = serde_json::from_str(rows.lines().next().unwrap_or("null")).unwrap();
            assert_eq!(row["reply"].as_str().map(str::trim), Some("ff6f"), "{rows}");
            assert_eq!(row["env"]["vars"]["DISABLE_TELEMETRY"], json!({ "bytes": "ff6f" }), "{rows}");
            // one of the first four names the rig lacks is in the row as null (#875)
            assert_eq!(row["env"]["vars"].get("CLAUDE_CONFIG_DIR"), Some(&Value::Null), "{rows}");
        }

        /// A rig run with DISABLE_TELEMETRY empty, DISABLE_AUTOUPDATER `auto`,
        /// DISABLE_ERROR_REPORTING unset and CLAUDE_CONFIG_DIR `dir`: the row
        /// of its one call, whose reply is the four as the call got them.
        fn text_env_row(name: &str, auto: &str, dir: &str) -> Value {
            let one = "=== env-e\nkind: bug\nwindow: bash · bash · /home/u\n\
                expect: write\nmust: ok\n--- request\nfix this\n";
            let dump = "#!/bin/sh\n[ \"$1\" = --version ] && { echo 9.9.9; exit 0; }\ncat >/dev/null\n\
                echo \"${DISABLE_TELEMETRY-unset},${DISABLE_AUTOUPDATER-unset},${DISABLE_ERROR_REPORTING-unset},\
                ${CLAUDE_CONFIG_DIR-unset}.\"\n";
            let set = [("DISABLE_TELEMETRY", ""), ("DISABLE_AUTOUPDATER", auto), ("CLAUDE_CONFIG_DIR", dir)];
            let env = set.map(|(k, v)| (k, OsStr::new(v)));
            let (code, out, err, rows) = rig_run_env(name, one, dump, &[], &env);
            assert_eq!(code, Some(0), "{out}{err}");
            serde_json::from_str(rows.lines().next().unwrap_or("null")).unwrap()
        }

        /// #875: the rig's own lookup at both ends for values that are text.
        /// An empty call variable, a long text one and a long one of the first
        /// four names, with capitals and a space at each end, reach the call,
        /// and the row records each as the call got it, an unset call name too.
        #[test]
        fn a_rig_run_records_an_empty_and_a_text_variable_as_the_call_got_them() {
            let long = format!(" {} ", "/Made-Up/".repeat(40));
            let row = text_env_row("quiet-env-text", &long, &long);
            assert_eq!(row["reply"].as_str().map(str::trim), Some(format!(",{long},1,{long}.").as_str()));
            let names = [
                "DISABLE_TELEMETRY",
                "DISABLE_AUTOUPDATER",
                "DISABLE_ERROR_REPORTING",
                "CLAUDE_CONFIG_DIR",
            ];
            let got = names.map(|k| row["env"]["vars"][k].clone());
            // a name the rig lacks is recorded as the 1 the call got
            assert_eq!(got, ["", long.as_str(), "1", long.as_str()].map(Value::from), "{row}");
        }

        /// #875: an empty value of one of the first four names is recorded as
        /// empty too, through the rig's own lookup.
        #[test]
        fn a_rig_run_records_an_empty_config_dir_as_empty() {
            let row = text_env_row("quiet-env-empty-dir", "0", "");
            assert_eq!(row["reply"].as_str().map(str::trim), Some(",0,1,."), "{row}");
            assert_eq!(row["env"]["vars"]["CLAUDE_CONFIG_DIR"], "", "{row}");
        }

        // ---------------------------------------------------------------- batch questions

        /// The row of a rig run whose one ask case gets `reply` from a stand-in
        /// claude, without the fields a run (`ms`, `env`) or a prompt edit
        /// (`system`, `prompt`) changes.
        fn asked_row(name: &str, reply: &str) -> Value {
            let one = "=== bq-ask\nkind: bug\nwindow: bash · bash · /home/u\n\
                expect: ask\nask_any: zq-port\n--- request\ndeploy it\n";
            let script =
                format!("#!/bin/sh\n[ \"$1\" = --version ] && {{ echo 9.9.9; exit 0; }}\ncat >/dev/null\nprintf '%s\\n' '{reply}'\n");
            let (code, out, err, rows) = rig_run_with(name, one, &script, &[]);
            assert_eq!(code, Some(0), "{out}{err}");
            let mut row: Value = serde_json::from_str(rows.lines().next().unwrap_or("null")).unwrap();
            for k in ["ms", "system", "prompt", "env"] {
                row.as_object_mut().unwrap().remove(k);
            }
            row
        }

        #[test]
        fn a_rig_run_scores_a_two_question_batch_as_asked_on_its_second_question() {
            let reply = "<question>Which host?</question><option>lab</option><option>prod</option>\
                <question>Which zq-port?</question><option>80</option><option>443</option>";
            let row = asked_row("bq-batch", reply);
            assert_eq!((&row["asked"], &row["pass"]), (&json!(true), &json!(true)), "{row}");
            let want = "1. Which host? [lab | prod] 2. Which zq-port? [80 | 443]";
            assert_eq!(row["question"], want, "{row}");
        }

        /// The row master wrote for this reply, but for the fields [`asked_row`] drops.
        #[test]
        fn a_rig_run_row_of_one_question_is_as_before_batches() {
            let row = asked_row(
                "bq-single",
                "<question>Which zq-port?</question><option>80</option><option>443</option>",
            );
            let want = r#"{"id":"bq-ask","kind":"bug","expect":"ask","run":0,"model":"sonnet","reads":null,"files_read":null,"error":null,"asked":true,"pass":true,"question":"Which zq-port? [80 | 443]","missing":[],"forbidden":[],"wrong_type":null,"cost_usd":null,"in_tokens":null,"out_tokens":null,"refused":false,"holdout":false,"reply":"<question>Which zq-port?</question><option>80</option><option>443</option>\n","explore":false}"#;
            assert_eq!(row, serde_json::from_str::<Value>(want).unwrap());
        }

        /// Not a test of its own: the child [`rig_run`] starts.
        #[test]
        fn rig_child() {
            if let Ok(args) = std::env::var("PANEL_EVAL_RIG_ARGS") {
                println!();
                let o = opts(args.split('\n').map(String::from)).unwrap();
                run(&o, Err(std::io::Error::other("a test child has no rig binary")));
                std::process::exit(0);
            }
        }

        /// The lines of `text` that are not the tune case's own: its reply and
        /// critique hold phrases of every case.
        fn not_tune(text: &str) -> String {
            text.lines().filter(|l| !l.contains("tune-q")).collect::<Vec<_>>().join("\n")
        }

        #[test]
        fn a_run_prints_and_writes_no_held_out_phrase_and_every_tune_one() {
            for (name, extra) in [("quiet-run", &[][..]), ("quiet-judge", &["--judge"][..])] {
                let (code, out, err, rows) = rig_run(name, extra);
                assert_eq!(code, Some(0), "{name}: {out}{err}");
                let all = format!("{out}\n{err}\n{rows}");
                assert_eq!(leaked(&not_tune(&all)), Vec::<&str>::new(), "{name}: {all}");
                let tune = out.contains("has: ze-trap") && rows.contains("\"ze-trap\"");
                assert!(tune, "{name}: {all}");
                assert_eq!(rows.lines().count(), 3, "{name}: {rows}");
            }
        }

        #[test]
        fn compare_reads_a_held_out_rows_file_count_as_a_tune_rows_list() {
            let cases = parse_cases(QUIET).unwrap();
            let lines: Vec<String> = ["tune-q", "held-q"]
                .map(|id| {
                    let mut e = ended(&cases, id, LEAKY);
                    (e.explore, e.read) = (true, Some(vec!["/r/a.rs".into(), "/r/b.rs".into()]));
                    row_of(&e).to_string()
                })
                .into();
            let rows = read_rows("out", &lines.join("\n")).unwrap();
            assert_eq!(rows.iter().map(|r| r.files_read).collect::<Vec<_>>(), [Some(2), Some(2)]);
            assert_eq!(reads_line(&rows).unwrap(), "2.0 files mean, 2 at most, over 2 calls");
        }

        // --- #789: --router-prompt, on a stand-in claude ---

        /// A router prompt with blanks at its ends, which the call must keep.
        const ROUTER: &str = "ROUTER-789 send each request to one agent.\nNo trim here.  \n";

        /// A stand-in claude that copies each call's system prompt file into `cap`.
        fn router_claude(cap: &Path) -> String {
            let head = format!(
                "#!/bin/sh\n[ \"$1\" = --version ] && {{ echo 9.9.9; exit 0; }}\n{FMT_SH}\
                 while [ $# -gt 1 ] && [ \"$1\" != --system-prompt-file ]; do shift; done\n\
                 [ \"$1\" = --system-prompt-file ] || exit 3\n"
            );
            let tail = format!("cat >/dev/null\n{}", answer_sh("<prompt>al-beacon</prompt>"));
            format!("{head}cp \"$2\" \"$(mktemp '{}/sys.XXXXXX')\"\n{tail}", cap.display())
        }

        /// The `field` of each `--out` row in `rows`.
        fn fields(rows: &str, field: &str) -> Vec<Value> {
            rows.lines()
                .map(|l| serde_json::from_str::<Value>(l).unwrap()[field].clone())
                .collect()
        }

        #[test]
        fn a_router_run_hands_every_call_exactly_the_router_text() {
            let cap = scratch("router-cap");
            let router = cap.0.join("router.txt");
            std::fs::write(&router, ROUTER).unwrap();
            let flags = ["--router-prompt", &router.display().to_string()];
            let claude = router_claude(&cap.0);
            let (code, out, err, _) = rig_run_with("router-sys", QUIET, &claude, &flags);
            assert_eq!(code, Some(0), "{out}{err}");
            assert_eq!(sent(&cap.0, &router), [ROUTER; 3]);
        }

        #[test]
        fn a_router_runs_rows_hash_the_router_file_not_write_txt() {
            let d = scratch("router-rows");
            let router = d.0.join("router.txt");
            std::fs::write(&router, ROUTER).unwrap();
            let flags = ["--router-prompt", &router.display().to_string()];
            let (code, out, err, rows) = rig_run("router-on", &flags);
            assert_eq!(code, Some(0), "{out}{err}");
            let hash = json!(cockpit_tui::panel::prompts::files_hash(&[ROUTER]));
            assert_eq!(fields(&rows, "prompt"), vec![hash.clone(); 3]);
            assert_eq!(fields(&rows, "system"), vec![json!(format!("{:016x}", fnv(ROUTER))); 3]);
            // without the flag the rows keep the shipped write prompt's hash, as `load` trims it
            let (_, _, _, plain) = rig_run("router-off", &[]);
            let ship = [prompts::WRITE, prompts::WRITE_EXAMPLES].map(|t| t.trim_end_matches('\n'));
            let ship = json!(prompts::files_hash(&ship));
            assert_eq!(fields(&plain, "prompt"), vec![ship.clone(); 3]);
            assert_ne!(ship, hash);
        }

        /// The system prompt files the stand-in claude copied into `cap`.
        fn sent(cap: &Path, router: &Path) -> Vec<String> {
            let files = std::fs::read_dir(cap).unwrap().map(|e| e.unwrap().path());
            files.filter(|p| p != router).map(|p| std::fs::read_to_string(p).unwrap()).collect()
        }

        /// An `explore:` case under `--no-explore` is a text call, sent the router
        /// text alone; exploring, the request appends its where-note to it.
        #[test]
        fn a_router_explore_case_gets_the_where_note_only_when_it_explores() {
            let cases = ONE.replace("expect: write", "expect: write\nexplore: invoicer");
            let rows = [("router-noex", &["--no-explore"][..], false), ("router-ex", &[], true)];
            for (name, extra, explores) in rows {
                let cap = scratch(&format!("{name}-cap"));
                let router = cap.0.join("router.txt");
                std::fs::write(&router, ROUTER).unwrap();
                let r = router.display().to_string();
                let flags = [&["--router-prompt", r.as_str()][..], extra].concat();
                let claude = router_claude(&cap.0);
                let (code, out, err, rows) = rig_run_with(name, &cases, &claude, &flags);
                assert_eq!(code, Some(0), "{name}: {out}{err}");
                assert_eq!(fields(&rows, "explore"), [json!(explores)], "{name}");
                let read = fields(&rows, "files_read");
                assert!(explores || read == [Value::Null], "{name}: {rows}");
                let s = sent(&cap.0, &router);
                assert_eq!((s.len(), s[0] == ROUTER), (1, !explores), "{name}: {s:?}");
                let noted = s[0].starts_with(&format!("{ROUTER}\n\nThe repository is at "));
                assert_eq!(noted, explores, "{name}: {s:?}");
            }
        }

        /// A side holding a write run's rows and a router run's for the same
        /// ids is refused, naming both hashes; one prompt per side pairs.
        #[test]
        fn compare_refuses_a_side_mixing_router_and_write_rows_naming_both() {
            let d = scratch("router-mix");
            let router = d.0.join("router.txt");
            std::fs::write(&router, ROUTER).unwrap();
            let flags = ["--router-prompt", &router.display().to_string()];
            let (_, _, _, routed) = rig_run("router-mix-on", &flags);
            let (_, _, _, plain) = rig_run("router-mix-off", &[]);
            let rows = |t: &str| read_rows("rows", t).unwrap();
            let (m, w) = (PathBuf::from("mixed.jsonl"), PathBuf::from("write.jsonl"));
            let both = rows(&format!("{plain}{routed}"));
            let e = mixed_error(&[(&m, &both), (&w, &rows(&plain))]).unwrap();
            let wh = fields(&plain, "prompt")[0].as_str().unwrap().to_string();
            let rh = cockpit_tui::panel::prompts::files_hash(&[ROUTER]);
            for id in ["tune-q", "held-q", "held-ask"] {
                let want = format!("{id} in mixed.jsonl ({wh}, {rh})");
                assert!(e.contains(&want), "{id}: {e}");
            }
            assert!(!e.contains("write.jsonl"), "{e}");
            assert_eq!(mixed_error(&[(&w, &rows(&plain)), (&m, &rows(&routed))]), None);
        }

        // --- #1387: --pane-cwd-source, on a stand-in claude ---

        /// A made-up tune case on an agent's window: its command is Claude Code's.
        const AGENT_WINDOW: &str = "=== wf-tune\nkind: bug\nwindow: claude · claude · /home/u\n\
            expect: write\nmust: ok\n--- request\nfix this\n";

        /// A run with the flag sends the mark in its call's prompt, which the stand-in
        /// echoes into the row, and prints the summary's `work source` line; a run
        /// without it does neither.
        #[test]
        fn a_pane_cwd_source_run_sends_the_mark_and_says_so() {
            let line = "\nwork source     pane-cwd (--pane-cwd-source)\n";
            let marked = "<window>claude · claude · /home/u · work folder not confirmed (pane-cwd)</window>";
            let rows = [
                ("wf-on", &["--pane-cwd-source"][..], marked),
                ("wf-off", &[], "<window>claude · claude · /home/u</window>"),
            ];
            for (name, extra, window) in rows {
                let (code, out, err, rows) = rig_run_with(name, AGENT_WINDOW, ECHO_ALL, extra);
                assert_eq!(code, Some(0), "{name}: {out}{err}");
                let reply = fields(&rows, "reply");
                assert!(reply[0].as_str().is_some_and(|r| r.contains(window)), "{name}: {rows}");
                assert_eq!(out.contains(line), !extra.is_empty(), "{name}: {out}");
            }
        }

        /// #1644: a run hands an Explain case's call a folder it staged, never the
        /// case's path: the work folder its request names, which the stand-in keeps in
        /// its log, is under the rig's temp dir and ends in the path (#1652).
        #[test]
        fn a_rig_runs_an_explain_case_in_its_staged_folder() {
            let log = scratch("xp-staged-log");
            let claude = format!(
                "#!/bin/sh\n[ \"$1\" = --version ] && {{ echo 9.9.9; exit 0; }}\n{FMT_SH}cat > '{}/in'\n{}",
                log.0.display(),
                answer_sh("Tap 2.")
            );
            let (code, out, err, _) = rig_run_with("xp-staged", EXPLAIN, &claude, &[]);
            assert_eq!(code, Some(0), "{out}{err}");
            let sent = std::fs::read_to_string(log.0.join("in")).unwrap_or_default();
            let line = sent
                .lines()
                .find(|l| l.starts_with("work folder: "))
                .unwrap_or_else(|| panic!("no work folder: {sent}"));
            let staged = format!("work folder: {}/panel-eval-fixtures-", std::env::temp_dir().display());
            assert!(line.starts_with(&staged), "not under the rig's stage: {line}");
            assert!(line.ends_with("/case-xp-menu/home/u (session)"), "{line}");
        }

        /// A stand-in claude whose stream-json events read `a.rs` in the folder its
        /// `--add-dir` names (`none` without one), then answer with what it spent.
        const READS_ADDED: &str = r#"#!/bin/sh
[ "$1" = --version ] && { echo 9.9.9; exit 0; }
cat >/dev/null
d=none
while [ $# -gt 0 ]; do [ "$1" = --add-dir ] && d=$2; shift; done
printf '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"a","name":"Read","input":{"file_path":"%s/a.rs"}}]}}\n' "$d"
printf '%s\n' '{"type":"result","subtype":"success","result":"Tap 2.","total_cost_usd":0.03,"usage":{"input_tokens":5,"cache_read_input_tokens":6,"output_tokens":7}}'
"#;

        /// #1647: an Explain call reads its staged repo, never the case's path, and its
        /// row records what it read, as an exploring write's does, and what it spent,
        /// through the panel's own reader (#1881).
        #[test]
        fn a_rig_records_what_an_explain_call_read_in_its_staged_repo() {
            let (code, out, err, rows) = rig_run_with("xp-reads", EXPLAIN, READS_ADDED, &[]);
            assert_eq!(code, Some(0), "{out}{err}");
            let read = fields(&rows, "files_read");
            let path = read[0][0].as_str().unwrap_or_else(|| panic!("no files read: {rows}"));
            let tmp = std::fs::canonicalize(std::env::temp_dir()).unwrap();
            let staged = format!("{}/panel-eval-fixtures-", tmp.display());
            assert!(path.starts_with(&staged) && path.ends_with("/case-xp-menu/home/u/a.rs"), "{path}");
            assert_eq!(fields(&rows, "reads"), [json!([format!("Read {path}")])], "{rows}");
            let spent = ["cost_usd", "in_tokens", "out_tokens"].map(|f| fields(&rows, f));
            assert_eq!(spent, [[json!(0.03)], [json!(11)], [json!(7)]], "{rows}");
        }

        /// A stand-in claude that keeps the argv it was called with in `log`/argv, one word
        /// a line, and answers.
        fn argv_logged(log: &Path) -> String {
            format!(
                "#!/bin/sh\n[ \"$1\" = --version ] && {{ echo 9.9.9; exit 0; }}\n{FMT_SH}\
                 cat >/dev/null\nprintf '%s\\n' \"$@\" > '{}/argv'\n{}",
                log.display(),
                answer_sh("Tap 2.")
            )
        }

        /// #1666: the run's COCKPIT_PANEL_EFFORT picks an Explain case's profile as it picks
        /// the panel's: low is the text call with its limit, high reads its staged repo under the larger caps.
        #[test]
        fn a_rig_runs_an_explain_case_at_the_panels_effort() {
            let log = scratch("xp-effort-log");
            for (level, reads, budget) in [("low", false, "0.15"), ("high", true, "0.5")] {
                let env = [("COCKPIT_PANEL_EFFORT", OsStr::new(level))];
                let _ = std::fs::remove_file(log.0.join("argv"));
                let claude = argv_logged(&log.0);
                let (code, out, err, _) = rig_run_env(&format!("xp-effort-{level}"), EXPLAIN, &claude, &[], &env);
                assert_eq!(code, Some(0), "{level}: {out}{err}");
                let sent = std::fs::read_to_string(log.0.join("argv")).unwrap_or_default();
                let argv: Vec<&str> = sent.lines().collect();
                let at = |flag: &str| argv.iter().position(|x| *x == flag).and_then(|i| argv.get(i + 1).copied());
                let tools = if reads { "Read,Grep,Glob" } else { "" };
                let got = (at("--effort"), at("--tools"), argv.contains(&"--add-dir"), at("--max-budget-usd"));
                assert_eq!(got, (Some(level), Some(tools), reads, Some(budget)), "{level}: {argv:?}");
            }
        }

        // --- #789: a held-out router row keeps a closed-set label ---

        /// Made-up cases: a tune case and two held-out ones, each request with a
        /// `wk-` phrase no id, kind or rig line holds.
        const ROUTED: &str = "=== rt-tune\nkind: bug\nwindow: bash · bash · /home/u\n\
            expect: write\nmust: al-beacon\n--- request\nwk-tune fix this\n\
            === rt-ask\nkind: co-kd\nwindow: bash · bash · /home/u\n\
            expect: ask\nholdout: yes\nask_any: sf-gate\n--- request\nwk-ask route this\n\
            === rt-write\nkind: co-kd\nwindow: bash · bash · /home/u\n\
            expect: write\nholdout: yes\nmust: qz-lamp\n--- request\nwk-write route that\n";

        /// A stand-in claude that replies with the request it was sent.
        const ECHO_ALL: &str = "#!/bin/sh\n[ \"$1\" = --version ] && { echo 9.9.9; exit 0; }\n\
            cat\n";

        /// [`ROUTED`] run on `script` with `--router-prompt` when `router`.
        fn routed_run(name: &str, script: &str, router: bool) -> Ran {
            let d = scratch(&format!("{name}-rp"));
            let file = d.0.join("router.txt");
            std::fs::write(&file, ROUTER).unwrap();
            let file = file.display().to_string();
            let flags = if router { vec!["--router-prompt", file.as_str()] } else { vec![] };
            rig_run_with(name, ROUTED, script, &flags)
        }

        /// The `label` of `id`'s row in `rows`, `None` when the row has no such key.
        fn label_of(rows: &str, id: &str) -> Option<Value> {
            let rows = rows.lines().map(|l| serde_json::from_str::<Value>(l).unwrap());
            let row = rows.into_iter().find(|r| r["id"] == json!(id)).unwrap();
            row.as_object().unwrap().get("label").cloned()
        }

        #[test]
        fn a_held_out_router_row_echoing_its_request_is_labelled_other_and_shows_no_text() {
            let (code, out, err, rows) = routed_run("label-echo", ECHO_ALL, true);
            assert_eq!(code, Some(0), "{out}{err}");
            for id in ["rt-ask", "rt-write"] {
                assert_eq!(label_of(&rows, id), Some(json!("other")), "{id}: {rows}");
            }
            let held = rows.lines().filter(|l| !l.contains("rt-tune")).collect::<String>();
            let shown = format!("{out}\n{err}\n{held}");
            assert!(!shown.contains("wk-ask") && !shown.contains("wk-write"), "{shown}");
        }

        /// A stand-in claude replying ` Ask.` to rt-ask and `WRITE` to the rest.
        const WORDS: &str = "#!/bin/sh\n[ \"$1\" = --version ] && { echo 9.9.9; exit 0; }\n\
            case \"$(cat)\" in *wk-ask*) printf ' Ask.\\n' ;; *) printf 'WRITE\\n' ;; esac\n";

        /// Each held-out case's console line in `out`, mark and id, then all
        /// after the latency.
        fn held_lines(out: &str) -> Vec<String> {
            let ids = ["rt-ask", "rt-write"];
            let held = |l: &&str| ids.contains(&l.split_whitespace().nth(1).unwrap_or(""));
            let cut = |l: &str| {
                let (head, tail) = l.split_once(" ms  ")?;
                Some(format!("{} | {tail}", head.split(" want ").next()?))
            };
            out.lines().filter(held).filter_map(cut).collect()
        }

        #[test]
        fn a_router_run_prints_a_held_out_line_as_a_run_without_it() {
            let (_, on, _, _) = routed_run("label-line-on", WORDS, true);
            let (_, off, _, _) = routed_run("label-line-off", WORDS, false);
            let lines = held_lines(&on);
            assert_eq!(lines.len(), 2, "{on}");
            assert_eq!(lines, held_lines(&off), "{on}\n{off}");
        }

        #[test]
        fn a_held_out_router_row_keeps_an_ask_or_write_reply_as_its_label() {
            let (code, out, err, rows) = routed_run("label-word", WORDS, true);
            assert_eq!(code, Some(0), "{out}{err}");
            let want = [("rt-ask", "ask"), ("rt-write", "write"), ("rt-tune", "write")];
            for (id, label) in want {
                assert_eq!(label_of(&rows, id), Some(json!(label)), "{id}: {rows}");
            }
        }

        #[test]
        fn without_router_prompt_no_row_has_a_label_key() {
            let (code, out, err, rows) = routed_run("label-off", ECHO_ALL, false);
            assert_eq!(code, Some(0), "{out}{err}");
            for id in ["rt-tune", "rt-ask", "rt-write"] {
                assert_eq!(label_of(&rows, id), None, "{id}: {rows}");
            }
        }

        /// The `--out` row #801 wrote for [`QUIET`]'s held-q answered [`LEAKY`].
        const HELD_ROW: &str = concat!(
            r#"{"id":"held-q","kind":null,"expect":"write","run":0,"model":"sonnet","#,
            r#""system":"0000000000000001","prompt":"p","ms":7,"error":null,"asked":false,"#,
            r#""pass":false,"question":null,"missing":null,"forbidden":null,"wrong_type":null,"#,
            r#""cost_usd":null,"in_tokens":null,"out_tokens":null,"refused":false,"#,
            r#""holdout":true,"reply":null,"explore":false,"files_read":null,"reads":null,"#,
            r#""env":{},"missing_n":1,"forbidden_n":1}"#,
        );

        /// The `--out` row #801 wrote for [`QUIET`]'s tune-q answered [`LEAKY`].
        const TUNE_ROW: &str = concat!(
            r#"{"id":"tune-q","kind":"bug","expect":"write","run":0,"model":"sonnet","#,
            r#""system":"0000000000000001","prompt":"p","ms":7,"error":null,"asked":false,"#,
            r#""pass":false,"question":"","missing":["ga-relay"],"forbidden":["ze-trap"],"#,
            r#""wrong_type":null,"cost_usd":null,"in_tokens":null,"out_tokens":null,"#,
            r#""refused":false,"holdout":false,"reply":"<prompt>Use ze-trap, vi-nail,"#,
            r#" al-beacon and qz-lamp.</prompt>","explore":false,"files_read":null,"#,
            r#""reads":null,"env":{}}"#,
        );

        /// Without `--router-prompt`, a held-out and a tune row are byte for
        /// byte the rows #801 wrote.
        #[test]
        fn without_router_prompt_rows_are_byte_for_byte_as_before() {
            let cases = parse_cases(QUIET).unwrap();
            let row = |id| row_of(&ended(&cases, id, LEAKY)).to_string();
            assert_eq!(row("held-q"), HELD_ROW);
            assert_eq!(row("tune-q"), TUNE_ROW);
        }

        #[test]
        fn router_label_is_ask_write_or_other() {
            let rows = [
                ("bare ask", "ask", "ask"),
                ("padded, cased, one dot", " Write.\n", "write"),
                ("upper case", "ASK", "ask"),
                ("two dots", "ask..", "other"),
                ("two words", "ask it", "other"),
                ("a sentence", "I would write", "other"),
                ("other punctuation", "write!", "other"),
                ("empty", "", "other"),
                ("blank", " \n", "other"),
            ];
            for (name, reply, want) in rows {
                assert_eq!(router_label(reply), want, "{name}");
            }
        }

        #[test]
        fn a_held_out_router_row_keeps_its_label_and_nulls_its_reply() {
            let cases = parse_cases(QUIET).unwrap();
            let mut e = ended(&cases, "held-q", "write");
            e.router = true;
            let row = row_of(&e);
            assert_eq!((&row["label"], &row["reply"]), (&json!("write"), &Value::Null));
        }

        #[test]
        fn a_failed_router_call_is_labelled_other() {
            let cases = parse_cases(QUIET).unwrap();
            for id in ["tune-q", "held-q"] {
                let mut e = failed(&cases, id, "ask");
                e.router = true;
                assert_eq!(row_of(&e)["label"], json!("other"), "{id}");
            }
        }

        /// `blind_row` passes a `label` only as one of the three words: any
        /// other value, case text included, is null on a held-out row.
        #[test]
        fn blind_row_keeps_a_label_only_from_the_closed_set() {
            let rows = [
                ("case text", json!("wk-secret"), Value::Null),
                ("a word's case", json!("Ask"), Value::Null),
                ("a number", json!(1), Value::Null),
                ("ask", json!("ask"), json!("ask")),
                ("write", json!("write"), json!("write")),
                ("other", json!("other"), json!("other")),
            ];
            for (name, label, want) in rows {
                let row = blind_row(json!({"id": "x", "holdout": true, "label": label}));
                assert_eq!(row["label"], want, "{name}");
            }
        }

        #[test]
        fn a_tune_verdict_line_and_row_keep_the_critique() {
            let cases = parse_cases(QUIET).unwrap();
            let row = row_of(&ended(&cases, "tune-q", LEAKY));
            let want = format!("judge FAIL {:<24} says vi-nail, lacks em-quill", "tune-q");
            assert_eq!(verdict_line(&row, &quoting()), want);
            let mut rows = vec![(row, judge::Input::default())];
            judge_apply(&mut rows, &[0], &[quoting()], "haiku");
            assert_eq!(rows[0].0["critique"], json!("says vi-nail, lacks em-quill"));
        }

        // ------------------------------------------- #1405: Explain cases

        /// The row of each id in a run's `--out` rows.
        fn row_by_id(rows: &str, id: &str) -> Value {
            let mut all = rows.lines().map(|l| serde_json::from_str::<Value>(l).unwrap());
            all.find(|r| r["id"] == id).unwrap_or_else(|| panic!("no row {id}: {rows}"))
        }

        /// An Explain case routes as the panel's Explain does, a write as a write,
        /// and only the Explain row says its flow: a write row is as before.
        #[test]
        fn a_rig_run_routes_an_explain_case_to_the_explain_model() {
            let (code, out, err, rows) = rig_run_on("xp-route", &format!("{ONE}{EXPLAIN}"), &[]);
            assert_eq!(code, Some(0), "{out}{err}");
            let (write, explain) = (row_by_id(&rows, "crash"), row_by_id(&rows, "xp-menu"));
            assert_eq!((&write["model"], &explain["model"]), (&json!("sonnet"), &json!("haiku")));
            assert_eq!((write.get("flow"), &explain["flow"]), (None, &json!("explain")));
        }

        /// The router text replaces the write prompt: a run with an Explain case does
        /// not take it, before any call. `--judge` takes it (#935 W8): the due judge and
        /// the quality judge, never the rubric, ask about its answer, and a run whose
        /// every judge call gave no verdict exits 1.
        #[test]
        fn router_prompt_refuses_a_run_with_an_explain_case_and_judge_does_not() {
            let log = scratch("xp-refuse-log");
            let calls = log.0.join("calls");
            // the version probe of a run's fingerprint is no call
            let script = format!(
                "#!/bin/sh\n[ \"$1\" = --version ] && {{ echo 9.9.9; exit 0; }}\necho \"$*\" >> '{}'\n{FMT_SH}\
                 cat >/dev/null\n{}",
                calls.display(),
                answer_sh("Tap 2.")
            );
            let router = log.0.join("router.txt");
            std::fs::write(&router, ROUTER).unwrap();
            let router = router.display().to_string();
            let (code, out, err, _) = rig_run_with("xp-refuse-router", EXPLAIN, &script, &["--router-prompt", router.as_str()]);
            assert_eq!(code, Some(2), "{out}{err}");
            assert!(
                err.contains("panel_eval: --router-prompt is for write cases, and this run has explain cases"),
                "{err}"
            );
            assert!(!calls.exists(), "a refused run called claude");
            let (code, out, err, _) = rig_run_with("xp-refuse-judge", EXPLAIN, &script, &["--judge"]);
            assert_eq!(code, Some(1), "{out}{err}");
            assert!(!err.contains("is for write cases"), "{err}");
            assert!(err.contains("panel_eval: --judge: every judge call failed"), "{err}");
            let calls = std::fs::read_to_string(&calls).unwrap();
            let lines: Vec<&str> = calls.lines().collect();
            assert_eq!(lines.len(), 3, "the panel call, the due call and the quality call: {calls}");
            let judges = (lines[1].contains("sections-due"), lines[2].contains("sections-quality"));
            assert!(!lines[0].contains("sections-") && judges == (true, true), "{calls}");
            assert!(!calls.contains("judge-rubric"), "{calls}");
        }

        /// Made-up Explain cases, one tune and one held out.
        const EXPLAIN_QUIET: &str = "=== xp-tune\nkind: menu\nwindow: claude · claude · /home/u\nflow: explain\n\
            expect: write\nlead: tap 2\nagent_prompt: no\n--- request\nwhat next\n\
            === xp-held\nkind: co-xp\nwindow: claude · claude · /home/u\nflow: explain\n\
            expect: write\nholdout: yes\nlead: qz-tap\nagent_prompt: no\n--- request\nwhat now\n";

        #[test]
        fn an_explain_row_carries_flow_and_a_held_out_one_counts_its_lead() {
            let cases = parse_cases(EXPLAIN_QUIET).unwrap();
            let reply = "It waits.\n<prompt>Go on.</prompt>";
            let tune = row_of(&ended(&cases, "xp-tune", reply));
            let got = (&tune["flow"], &tune["ready"], &tune["ready_wrong"], &tune["lead_missing"]);
            assert_eq!(got, (&json!("explain"), &json!(true), &json!(true), &json!(["tap 2"])), "{tune}");
            let held = row_of(&ended(&cases, "xp-held", reply));
            let got = (&held["flow"], &held["ready"], &held["ready_wrong"], &held["lead_missing"]);
            assert_eq!(got, (&json!("explain"), &json!(true), &json!(true), &Value::Null), "{held}");
            assert_eq!(held["lead_missing_n"], json!(1), "{held}");
            assert!(!held.to_string().contains("qz-tap"), "{held}");
            let line = ended(&cases, "xp-tune", reply).line();
            assert!(line.ends_with("  answered, lead missing: tap 2"), "{line}");
            let line = ended(&cases, "xp-held", reply).line();
            assert!(line.ends_with("  held out: lead missing 1, prompt wrong 1"), "{line}");
        }

        // ------------------------------------------- #1570: whether a flow draws

        /// A stand-in Explain answer: a line, then a fence tagged `tag` per body.
        fn with_fences(tag: &str, bodies: &[&str]) -> String {
            let fences = bodies.iter().map(|b| format!("```{tag}\n{b}\n```\n"));
            format!("It waits.\n\n{}", fences.collect::<Vec<_>>().join("\n"))
        }

        /// Stand-in Explain answers, each with the word its row wants: a fence of
        /// another tag is no flow, and of several fences one that fails or drops
        /// is enough.
        fn mermaid_replies() -> [(&'static str, String); 7] {
            let (good, lossy) = ("sequenceDiagram\nA->>B: x", "sequenceDiagram\nA->>B: x\nactivate B");
            let bad = "sequenceDiagram\nA->>B: x\nfrobnicate A";
            [
                ("not_drawn", with_fences("mermaid", &[bad])),
                ("dropped", with_fences("mermaid", &[lossy])),
                ("drawn", with_fences("mermaid", &[good])),
                ("none", "It waits.".to_string()),
                ("none", with_fences("sh", &[bad])),
                ("not_drawn", with_fences("mermaid", &[good, lossy, bad])),
                ("dropped", with_fences("mermaid", &[good, lossy])),
            ]
        }

        /// #1570: an Explain row says whether the flow in its answer draws, and a
        /// write row has no such field.
        #[test]
        fn an_explain_row_says_whether_its_mermaid_flow_draws() {
            let cases = parse_cases(EXPLAIN_QUIET).unwrap();
            let replies = mermaid_replies();
            for (want, reply) in &replies {
                let row = row_of(&ended(&cases, "xp-tune", reply));
                assert_eq!(row["mermaid"], json!(want), "{reply:?}: {row}");
            }
            let write = parse_cases(ONE).unwrap();
            let row = row_of(&ended(&write, "crash", &replies[2].1));
            assert_eq!(row.get("mermaid"), None, "{row}");
        }

        /// #1570: a held-out row keeps `mermaid`, the tune row's word, which
        /// holds no case text.
        #[test]
        fn a_held_out_explain_row_keeps_mermaid() {
            let cases = parse_cases(EXPLAIN_QUIET).unwrap();
            for (_, reply) in mermaid_replies() {
                let tune = row_of(&ended(&cases, "xp-tune", &reply));
                let held = row_of(&ended(&cases, "xp-held", &reply));
                assert!(held["mermaid"].is_string(), "{reply:?}: {held}");
                assert_eq!(held["mermaid"], tune["mermaid"], "{reply:?}: {held}");
            }
        }

        /// A stand-in claude whose Explain answer turns on its request's word, in
        /// claude's result event: an Explain case reads its folder (#1881). `ans` puts its
        /// text in the event as it is, its `\n` json's own escape.
        const MERMAID_CLAUDE: &str = r#"#!/bin/sh
[ "$1" = --version ] && { echo 9.9.9; exit 0; }
ans() { printf '{"type":"result","is_error":false,"result":"%s"}\n' "$1"; }
case "$(cat)" in
*zq-bad*) ans 'It waits.\n\n```mermaid\nsequenceDiagram\nA->>B: x\nfrobnicate A\n```\n' ;;
*zq-drop*) ans 'It waits.\n\n```mermaid\nsequenceDiagram\nA->>B: x\nactivate B\n```\n' ;;
*zq-drawn*) ans 'It waits.\n\n```mermaid\nsequenceDiagram\nA->>B: x\n```\n' ;;
*) ans 'It waits.\n' ;;
esac
"#;

        /// #1570: a run's summary gives each value's share of the Explain answers.
        #[test]
        fn a_run_summary_counts_each_mermaid_value() {
            let case = |id: &str, word: &str| {
                format!(
                    "=== {id}\nkind: menu\nwindow: claude · claude · /home/u\nflow: explain\n\
                     expect: write\nholdout: yes\n--- request\nwhat now {word}\n"
                )
            };
            let words = ["zq-none", "zq-drawn", "zq-drop", "zq-bad", "zq-drop"];
            let cases: String = words.iter().enumerate().map(|(i, w)| case(&format!("xp-mm{i}"), w)).collect();
            let (code, out, err, rows) = rig_run_with("xp-mermaid", &cases, MERMAID_CLAUDE, &[]);
            assert_eq!(code, Some(0), "{out}{err}");
            let want = "\nmermaid         none 20% (1/5)  drawn 20% (1/5)  dropped 40% (2/5)  not_drawn 20% (1/5)\n";
            assert!(out.contains(want), "{out}");
            assert_eq!(row_by_id(&rows, "xp-mm3")["mermaid"], json!("not_drawn"), "{rows}");
        }

        /// #1721: a run of an Explain case under an `explain.txt` override names it on
        /// the summary's system prompt line, and not a write override beside it.
        #[test]
        fn a_run_of_an_explain_case_names_its_explain_override() {
            let cfg = scratch("xp-1721-cfg");
            let p = cfg.0.join("tmux-cockpit/prompts");
            std::fs::create_dir_all(&p).unwrap();
            for f in ["explain.txt", "write.txt"] {
                std::fs::write(p.join(f), "qz-stand-in").unwrap();
            }
            let case = "=== xp-src\nkind: menu\nwindow: claude · claude · /home/u\nflow: explain\n\
                        expect: write\nholdout: yes\n--- request\nwhat now\n";
            let env = [("XDG_CONFIG_HOME", cfg.0.as_os_str())];
            let (code, out, err, _) = rig_run_env("xp-1721", case, MERMAID_CLAUDE, &[], &env);
            assert_eq!(code, Some(0), "{out}{err}");
            let line = out.lines().find(|l| l.starts_with("system prompt   ")).unwrap_or_default();
            let named = p.join("explain.txt").display().to_string();
            assert!(line.contains(&named) && !line.contains("write.txt"), "{line}");
        }

        // ------------------------------------------- #2298: what a drawn flow marks

        /// Stand-in flow bodies: a done step cites `#12`, so it is done, not claimed.
        const DONE: &str = "sequenceDiagram\nA->>B: go\n%% status: done #12";
        const NEED: &str = "Note over A: NEED FROM YOU: tap 2";

        /// The `flow_here` and `flow_need` fields of the tune and the held-out row
        /// for `reply`, which must agree: they hold no case text.
        fn marks_of(reply: &str) -> (Option<Value>, Option<Value>) {
            let cases = parse_cases(EXPLAIN_QUIET).unwrap();
            let tune = row_of(&ended(&cases, "xp-tune", reply));
            let held = row_of(&ended(&cases, "xp-held", reply));
            for k in ["flow_here", "flow_need"] {
                assert_eq!(held.get(k), tune.get(k), "{k} {reply:?}: {held}");
            }
            (tune.get("flow_here").cloned(), tune.get("flow_need").cloned())
        }

        /// #2298: a flow whose running step is the user's and that holds a NEED FROM
        /// YOU note marks both.
        #[test]
        fn a_flow_with_a_current_step_and_a_need_marks_both() {
            let body = format!("{DONE}\nB->>A: wait\n%% status: running\n{NEED}");
            let got = marks_of(&with_fences("mermaid", &[body.as_str()]));
            assert_eq!(got, (Some(json!(true)), Some(json!(true))));
        }

        /// #2298: a flow whose steps all carry a status, every one done, with no need
        /// marks neither: a status alone is no current step.
        #[test]
        fn a_flow_with_every_step_done_and_no_need_marks_neither() {
            let body = format!("{DONE}\nB->>A: back\n%% status: done #13");
            let got = marks_of(&with_fences("mermaid", &[body.as_str()]));
            assert_eq!(got, (Some(json!(false)), Some(json!(false))));
        }

        /// #2298: a flow with a running step and no need marks the step alone.
        #[test]
        fn a_flow_with_a_current_step_alone_marks_here_only() {
            let body = format!("{DONE}\nB->>A: wait\n%% status: running");
            let got = marks_of(&with_fences("mermaid", &[body.as_str()]));
            assert_eq!(got, (Some(json!(true)), Some(json!(false))));
        }

        /// #2298: a flow whose steps are all done and that holds a need marks the need
        /// alone.
        #[test]
        fn a_flow_with_a_need_alone_marks_need_only() {
            let body = format!("{DONE}\n{NEED}");
            let got = marks_of(&with_fences("mermaid", &[body.as_str()]));
            assert_eq!(got, (Some(json!(false)), Some(json!(true))));
        }

        /// #2298: an Explain answer with no flow, a fence of another tag or one flow
        /// that fails to parse has both fields, null.
        #[test]
        fn an_answer_without_a_drawn_flow_has_null_flow_marks() {
            let bad = "sequenceDiagram\nA->>B: x\nfrobnicate A";
            for reply in ["It waits.".to_string(), with_fences("sh", &[DONE]), with_fences("mermaid", &[bad])] {
                assert_eq!(marks_of(&reply), (Some(Value::Null), Some(Value::Null)), "{reply:?}");
            }
        }

        /// #2298: an answer is scored only when all its flows draw: a flow that marks
        /// both beside one that fails to parse leaves both fields null.
        #[test]
        fn a_flow_beside_one_that_fails_to_parse_has_null_flow_marks() {
            let both = format!("{DONE}\nB->>A: wait\n%% status: running\n{NEED}");
            let bad = "sequenceDiagram\nA->>B: x\nfrobnicate A";
            let got = marks_of(&with_fences("mermaid", &[both.as_str(), bad]));
            assert_eq!(got, (Some(Value::Null), Some(Value::Null)));
        }

        /// A stand-in claude whose Explain answer's flow turns on its request's word.
        const MARKS_CLAUDE: &str = r#"#!/bin/sh
[ "$1" = --version ] && { echo 9.9.9; exit 0; }
ans() { printf '{"type":"result","is_error":false,"result":"%s"}\n' "$1"; }
case "$(cat)" in
*zq-both*) ans 'It waits.\n\n```mermaid\nsequenceDiagram\nA->>B: go\n%% status: done #12\nB->>A: wait\n%% status: running\nNote over A: NEED FROM YOU: tap 2\n```\n' ;;
*zq-here*) ans 'It waits.\n\n```mermaid\nsequenceDiagram\nA->>B: go\n%% status: done #12\nB->>A: wait\n%% status: running\n```\n' ;;
*zq-need*) ans 'It waits.\n\n```mermaid\nsequenceDiagram\nA->>B: go\n%% status: done #12\nNote over A: NEED FROM YOU: tap 2\n```\n' ;;
*zq-neither*) ans 'It waits.\n\n```mermaid\nsequenceDiagram\nA->>B: go\n%% status: done #12\n```\n' ;;
*) ans 'It waits.\n' ;;
esac
"#;

        /// #2298: a run's summary gives, of the answers whose flows draw, the share
        /// that marks the user's step and the share that holds a need.
        #[test]
        fn a_run_summary_gives_the_flow_marks_of_the_drawn_flows() {
            let case = |id: &str, word: &str| {
                format!(
                    "=== {id}\nkind: menu\nwindow: claude · claude · /home/u\nflow: explain\n\
                     expect: write\nholdout: yes\n--- request\nwhat now {word}\n"
                )
            };
            let words = ["zq-none", "zq-both", "zq-here", "zq-need", "zq-neither"];
            let cases: String = words.iter().enumerate().map(|(i, w)| case(&format!("xp-fm{i}"), w)).collect();
            let (code, out, err, rows) = rig_run_with("xp-marks", &cases, MARKS_CLAUDE, &[]);
            assert_eq!(code, Some(0), "{out}{err}");
            assert!(out.contains("\nflow marks      here 50% (2/4)  need 50% (2/4)\n"), "{out}");
            assert_eq!(row_by_id(&rows, "xp-fm1")["flow_need"], json!(true), "{rows}");
        }

        // ------------------------------------------- #1613: whether an answer cites the list

        /// Made-up Explain cases listing [`CHANGE_LINES`], one tune and one held out.
        fn changed() -> String {
            let case = |id: &str, held: &str| {
                format!(
                    "=== {id}\nkind: menu\nwindow: claude · claude · /home/u\nflow: explain\n\
                     expect: write\n{held}--- changes\n{CHANGE_LINES}--- request\nwhat changed\n"
                )
            };
            format!("{}{}", case("xp-ch-tune", ""), case("xp-ch-held", "holdout: yes\n"))
        }

        /// Stand-in answers to a case listing [`CHANGE_LINES`], each with the word its
        /// row wants. A sha of 7 to 11 digits is the listed one when that starts with
        /// it, a longer one when it starts with the listed one; a `#N` is a listed PR
        /// or issue; the `<prompt>` counts; a number, an uppercase or digit-free hex
        /// word, a run id and a `#` before a letter cite nothing.
        fn grounding_replies() -> [(&'static str, &'static str); 11] {
            [
                ("none", "It waits."),
                ("none", "Nothing defaced: 1234567 rows, 0A1B2C3, CI run 99, #x and #7a."),
                ("grounded", "Fixed in `0a1b2c3` by PR #12; see #7."),
                ("grounded", "0a1b2c3d4e5 and 0a1b2c3d4e5f landed."),
                ("grounded", "Commit 0a1b2c3d4e5f6a7b8c9d0e1f2a3b4c5d6e7f8a9b landed."),
                ("ungrounded", "Fixed in 0a1b2c4."),
                ("ungrounded", "Commit 0a1b2c3d4e5e6a7b landed."),
                ("ungrounded", "See #13."),
                ("ungrounded", "See issue #99 and 0a1b2c3."),
                ("ungrounded", "CI run 99 is red: #99."),
                ("ungrounded", "It waits.\n<prompt>Revert 9abcdef0.</prompt>"),
            ]
        }

        /// #1613: an Explain row whose case lists what changed says whether its answer
        /// cites only listed items; an Explain row without a list and a write row have
        /// no such field, so they stay as they were.
        #[test]
        fn an_explain_row_with_changes_says_whether_its_citations_are_listed() {
            let cases = parse_cases(&changed()).unwrap();
            for (want, reply) in grounding_replies() {
                let row = row_of(&ended(&cases, "xp-ch-tune", reply));
                assert_eq!(row["grounding"], json!(want), "{reply:?}: {row}");
            }
            let plain = parse_cases(EXPLAIN_QUIET).unwrap();
            let row = row_of(&ended(&plain, "xp-tune", "Fixed in 0a1b2c4."));
            assert_eq!(row.get("grounding"), None, "{row}");
            let write = parse_cases(ONE).unwrap();
            let row = row_of(&ended(&write, "crash", "Fixed in 0a1b2c4."));
            assert_eq!(row.get("grounding"), None, "{row}");
        }

        /// #1613: a held-out row keeps `grounding`, the tune row's word, which holds no
        /// case text: every Explain case is held out.
        #[test]
        fn a_held_out_explain_row_keeps_grounding() {
            let cases = parse_cases(&changed()).unwrap();
            for (_, reply) in grounding_replies() {
                let tune = row_of(&ended(&cases, "xp-ch-tune", reply));
                let held = row_of(&ended(&cases, "xp-ch-held", reply));
                assert!(held["grounding"].is_string(), "{reply:?}: {held}");
                assert_eq!(held["grounding"], tune["grounding"], "{reply:?}: {held}");
            }
        }

        /// A stand-in claude whose Explain answer turns on its request's word, in
        /// claude's result event, as [`MERMAID_CLAUDE`]'s.
        const GROUNDING_CLAUDE: &str = r#"#!/bin/sh
[ "$1" = --version ] && { echo 9.9.9; exit 0; }
ans() { printf '{"type":"result","is_error":false,"result":"%s"}\n' "$1"; }
case "$(cat)" in
*zg-cite*) ans 'Fixed in 0a1b2c3 by PR #12.\n' ;;
*zg-made*) ans 'Fixed in 0a1b2c4 by PR #13.\n' ;;
*) ans 'It waits.\n' ;;
esac
"#;

        /// #1613: a run's summary gives each value's share of the answers whose case
        /// lists what changed; an Explain case with no list is not counted.
        #[test]
        fn a_run_summary_counts_each_grounding_value() {
            let case = |id: &str, word: &str, list: &str| {
                format!(
                    "=== {id}\nkind: menu\nwindow: claude · claude · /home/u\nflow: explain\n\
                     expect: write\nholdout: yes\n{list}--- request\nwhat changed {word}\n"
                )
            };
            let list = format!("--- changes\n{CHANGE_LINES}");
            let words = ["zg-none", "zg-cite", "zg-made", "zg-made"];
            let listed: String = words
                .iter()
                .enumerate()
                .map(|(i, w)| case(&format!("xp-gr{i}"), w, &list))
                .collect();
            let cases = format!("{listed}{}", case("xp-gr-plain", "zg-cite", ""));
            let (code, out, err, _) = rig_run_with("xp-grounding", &cases, GROUNDING_CLAUDE, &[]);
            assert_eq!(code, Some(0), "{out}{err}");
            let want = "\ngrounding       none 25% (1/4)  grounded 25% (1/4)  ungrounded 50% (2/4)\n";
            assert!(out.contains(want), "{out}");
        }

        // ------------------------------------------- #935 W8: the template's sections

        /// An Explain answer with each of the template's six sections, in its order.
        const FULL: &str = "Tap 2 to keep it.\n\nStatus:\nThe agent asked to edit kq-file and waits for your pick.\n\n\
            ```mermaid\nsequenceDiagram\nU->>A: edit kq-file\nNote over U: NEED FROM YOU: tap 2\n```\n\n\
            What changed:\nabc1234 dropped the old flag.\n\nOptions:\n- Tap 1: allow the edit.\n- Tap 2: keep the file.\n\
            Pick: 2, since the edit is not needed.\nSwitch if: you want the new flag.\n<prompt>Keep kq-file as it is.</prompt>";

        /// Explain answers and the sections each holds, in reply order.
        fn section_replies() -> [(&'static str, Vec<&'static str>); 9] {
            [
                (FULL, vec!["lead", "status", "flow", "changes", "options", "prompt"]),
                // markdown marks around a heading, and text after its colon
                (
                    "Tap 2.\n**Status:** idle\n## What changed:\nabc1234",
                    vec!["lead", "status", "changes"],
                ),
                // a plain answer: the lead alone, of any length
                ("36.\nIt is 0.15 times 240.\nNo more.\nDone.", vec!["lead"]),
                // a heading's word inside a line is no heading
                ("The Status: line says idle.\nTap 2.", vec!["lead"]),
                // three lines before the first heading are no lead
                ("One.\nTwo.\nThree.\nStatus:\nidle", vec!["status"]),
                // two are, and the blank line before the heading is not a third
                ("One.\nTwo.\n\nStatus:\nidle", vec!["lead", "status"]),
                // an answer that opens with a section has no lead
                ("Status:\nidle", vec!["status"]),
                // a fence's opening and closing lines are not the lead's, its body is
                ("```\ngit push\n```\nStatus:\nidle", vec!["lead", "status"]),
                // a heading's word in a fence that is not a flow is no heading
                ("Tap 2.\n```sh\nStatus: 200\n```", vec!["lead"]),
            ]
        }

        /// #935 W8: an Explain row names the template's sections its answer holds, in
        /// reply order, and a write row has no such field.
        #[test]
        fn an_explain_row_names_the_template_sections_it_holds() {
            let cases = parse_cases(EXPLAIN_QUIET).unwrap();
            for (reply, want) in section_replies() {
                let row = row_of(&ended(&cases, "xp-tune", reply));
                assert_eq!(row["sections_found"], json!(want), "{reply:?}: {row}");
            }
            let write = parse_cases(ONE).unwrap();
            let row = row_of(&ended(&write, "crash", FULL));
            for k in ["sections_found", "sections_in_order", "options_shape"] {
                assert_eq!(row.get(k), None, "{k}: {row}");
            }
        }

        /// #935 W8: the sections come in the template's order, each once: lead
        /// first, the prompt last.
        #[test]
        fn an_explain_row_says_whether_its_sections_are_in_order() {
            let cases = parse_cases(EXPLAIN_QUIET).unwrap();
            let rows = [
                (FULL, true),
                ("Status:\nidle\n<prompt>Go on.</prompt>", true),
                ("Tap 2.\nOptions:\n- a\n- b\nPick: a\nSwitch if: b\nStatus:\nidle", false),
                ("Tap 2.\nStatus:\nidle\nStatus:\nbusy", false),
            ];
            for (reply, want) in rows {
                let row = row_of(&ended(&cases, "xp-tune", reply));
                assert_eq!(row["sections_in_order"], json!(want), "{reply:?}: {row}");
            }
        }

        /// #935 W8: an Options block has 2 or 3 "- " lines, then a Pick: line, then a
        /// Switch if: line; an answer with no Options block has no shape.
        #[test]
        fn an_explain_row_says_whether_its_options_have_the_template_shape() {
            let cases = parse_cases(EXPLAIN_QUIET).unwrap();
            let opts = |lines: &str| format!("Tap 2.\nOptions:\n{lines}");
            let rows = [
                (FULL.to_string(), json!(true)),
                (opts("- a\n- b\n- c\n**Pick:** b\n**Switch if:** c"), json!(true)),
                (opts("- a\nPick: a\nSwitch if: b"), json!(false)),
                (opts("- a\n- b\n- c\n- d\nPick: a\nSwitch if: b"), json!(false)),
                (opts("- a\n- b\nSwitch if: b"), json!(false)),
                (opts("- a\n- b\nPick: a"), json!(false)),
                // the block ends at the next section: a Switch if: past it is not the block's
                (opts("- a\n- b\nPick: a\nStatus:\nidle\nSwitch if: b"), json!(false)),
                // blank lines inside the block are skipped
                (opts("- a\n\n- b\nPick: a\nSwitch if: b"), json!(true)),
                ("Tap 2.".to_string(), Value::Null),
            ];
            for (reply, want) in rows {
                let row = row_of(&ended(&cases, "xp-tune", &reply));
                assert_eq!(row["options_shape"], want, "{reply:?}: {row}");
            }
        }

        /// #935 W8: a held-out row keeps the three fields, the tune row's: section
        /// names and booleans hold no case text.
        #[test]
        fn a_held_out_explain_row_keeps_its_sections() {
            let cases = parse_cases(EXPLAIN_QUIET).unwrap();
            for (reply, _) in section_replies() {
                let tune = row_of(&ended(&cases, "xp-tune", reply));
                let held = row_of(&ended(&cases, "xp-held", reply));
                for k in ["sections_found", "sections_in_order"] {
                    assert!(!held[k].is_null(), "{k}: {reply:?}: {held}");
                }
                for k in ["sections_found", "sections_in_order", "options_shape"] {
                    assert_eq!(held[k], tune[k], "{k}: {reply:?}: {held}");
                }
            }
        }

        /// #935 W8: a run's summary gives each section's share of the Explain answers,
        /// the share in order, and the share of Options blocks of the template's shape;
        /// an asking reply is counted apart.
        #[test]
        fn a_run_summary_gives_each_sections_share() {
            let bad = "Tap 2.\nOptions:\n- a\nPick: a\nSwitch if: b\nStatus:\nidle";
            let ask = "<question>Which file?</question><option>kq-file</option><option>kq-other</option>";
            let answers = [("zs-full", FULL), ("zs-plain", "36."), ("zs-bad", bad), ("zs-ask", ask)];
            let arms: String = answers
                .iter()
                .map(|(w, a)| format!("*{w}*) cat <<'ZQEOF'\n{}\nZQEOF\n;;\n", fake::result_event(a)))
                .collect();
            let claude = format!("#!/bin/sh\n[ \"$1\" = --version ] && {{ echo 9.9.9; exit 0; }}\ncase \"$(cat)\" in\n{arms}esac\n");
            let cases: String = answers
                .iter()
                .enumerate()
                .map(|(i, (w, _))| {
                    format!(
                        "=== xp-se{i}\nkind: menu\nwindow: claude · claude · /home/u\nflow: explain\n\
                         expect: either\nholdout: yes\n--- request\nwhat now {w}\n"
                    )
                })
                .collect();
            let (code, out, err, _) = rig_run_with("xp-sections", &cases, &claude, &[]);
            assert_eq!(code, Some(0), "{out}{err}");
            let want = "\nsections        lead 100% (3/3)  status 67% (2/3)  flow 33% (1/3)  changes 33% (1/3)  \
                        options 67% (2/3)  prompt 33% (1/3)  in order 67% (2/3)  options shape 50% (1/2)  \
                        (3 answers, 1 asked)\n";
            assert!(out.contains(want), "{out}");
        }

        // ------------------------------------------- #935 W8: the due judge

        /// The verdict lines a due judge gives when status and prompt are due, and
        /// flow, changes and options are not.
        const DUE_SP: &str = "status: YES\nflow: NO\nchanges: NO\noptions: NO\nprompt: YES";

        /// #935 W8: a stand-in claude for the section judges. Each arm is (word,
        /// answer, verdict): the panel call whose input holds `word` gets `answer`, and
        /// the due call (its input ends "Say which sections are due.") whose input holds
        /// it gets `verdict`. Each of `quality` is (word, verdict) for the quality call
        /// (its input ends "Say how each section does."); a quality call with no arm
        /// gets an empty answer. Each call's argv goes to `log`/calls, each due call's
        /// input to `log`/due-<word> and each quality call's to `log`/quality-<word>,
        /// and each judge's system prompt to `log`/due-system or `log`/quality-system.
        fn judge_claude(log: &Path, arms: &[(&str, &str, &str)], quality: &[(&str, &str)]) -> String {
            let d = log.display();
            let (mut save, mut verdicts, mut answers) = (String::new(), String::new(), String::new());
            for (w, answer, verdict) in arms {
                save.push_str(&format!("*{w}*) printf '%s' \"$in\" > '{d}/due-{w}' ;;\n"));
                verdicts.push_str(&format!("*{w}*) cat <<'ZQEOF'\n{verdict}\nZQEOF\n;;\n"));
                answers.push_str(&format!("*{w}*) {};;\n", answer_sh(answer)));
            }
            let (mut rate_save, mut rated) = (String::new(), String::new());
            for (w, verdict) in quality {
                rate_save.push_str(&format!("*{w}*) printf '%s' \"$in\" > '{d}/quality-{w}' ;;\n"));
                rated.push_str(&format!("*{w}*) cat <<'ZQEOF'\n{verdict}\nZQEOF\n;;\n"));
            }
            format!(
                "#!/bin/sh\n[ \"$1\" = --version ] && {{ echo 9.9.9; exit 0; }}\necho \"$*\" >> '{d}/calls'\n{FMT_SH}\
                 sys=\nprev=\nfor a; do [ \"$prev\" = --system-prompt-file ] && sys=$a; prev=$a; done\nin=$(cat)\n\
                 case \"$in\" in\n*'Say how each section does.'*)\ncat \"$sys\" > '{d}/quality-system'\n\
                 case \"$in\" in\n{rate_save}esac\ncase \"$in\" in\n{rated}esac ;;\n\
                 *'Say which sections are due.'*)\ncat \"$sys\" > '{d}/due-system'\ncase \"$in\" in\n{save}esac\n\
                 case \"$in\" in\n{verdicts}esac ;;\n*) case \"$in\" in\n{answers}esac ;;\nesac\n"
            )
        }

        /// [`judge_claude`] with no quality arm: every quality call gets an empty
        /// answer, which gives no verdict.
        fn due_claude(log: &Path, arms: &[(&str, &str, &str)]) -> String {
            judge_claude(log, arms, &[])
        }

        /// An Explain case `xp-du<i>` whose request holds `word`, with `list` (a
        /// `--- changes` section, or nothing) before it, held out or not.
        fn due_case(i: usize, word: &str, list: &str, held: bool) -> String {
            let holdout = if held { "yes" } else { "no" };
            format!(
                "=== xp-du{i}\nkind: menu\nwindow: claude · claude · /home/u\nflow: explain\n\
                 expect: either\nholdout: {holdout}\n{list}--- request\nwhat now {word}\n"
            )
        }

        /// A rig run's `--out` rows, in case order.
        fn out_rows(rows: &str) -> Vec<Value> {
            rows.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
        }

        /// #935 W8: with --judge, an Explain answer's row gets the due judge's verdict
        /// per section, with the judge's model, cost and question hash, and the run
        /// prints a line per section. The write rubric is not called for it.
        #[test]
        fn an_explain_answer_with_judge_gets_the_due_verdicts() {
            let log = scratch("xp-due-log");
            let claude = due_claude(&log.0, &[("zd-one", FULL, DUE_SP)]);
            let (code, out, err, rows) = rig_run_with("xp-due", &due_case(0, "zd-one", "", false), &claude, &["--judge"]);
            assert_eq!(code, Some(0), "{out}{err}");
            let rows = out_rows(&rows);
            let row = &rows[0];
            let due = json!({"status": true, "flow": false, "changes": false, "options": false, "prompt": true});
            assert_eq!(row["sections_due"], due, "{row}");
            assert_eq!(row["sections_due_model"], json!(judge::DEFAULT_MODEL), "{row}");
            assert!(row["sections_due_hash"].as_str().is_some_and(|h| h.len() == 16), "{row}");
            assert!(row.as_object().unwrap().contains_key("sections_due_cost_usd"), "{row}");
            let want = "\nsection status  due 1/1  present when due 100% (1/1)  present when not -\n";
            assert!(out.contains(want), "{out}");
            let calls = std::fs::read_to_string(log.0.join("calls")).unwrap();
            assert_eq!(calls.lines().filter(|l| l.contains("judge-rubric")).count(), 0, "{calls}");
            assert_eq!(calls.lines().filter(|l| l.contains("sections-due")).count(), 1, "{calls}");
        }

        /// #935 W8: the due judge's answer gives one `name: YES|NO` line per asked
        /// section and nothing else. A missing, repeated or unknown name or another
        /// value gives no verdict, and no error shows the answer's text: an unknown
        /// name's reason is "a name that is not a section".
        #[test]
        fn a_due_answer_out_of_its_form_gives_no_verdict() {
            let log = scratch("xp-due-form-log");
            let arms = [
                ("zd-miss", FULL, "status: YES\nflow: NO\noptions: NO"),
                (
                    "zd-twice",
                    FULL,
                    "status: YES\nstatus: NO\nflow: NO\nchanges: NO\noptions: NO\nprompt: NO",
                ),
                (
                    "zd-odd",
                    FULL,
                    "status: YES\nflow: NO\nchanges: NO\noptions: NO\nprompt: NO\nzz-leak: YES",
                ),
                ("zd-value", FULL, "status: zz-leak\nflow: NO\nchanges: NO\noptions: NO\nprompt: NO"),
                ("zd-good", FULL, DUE_SP),
            ];
            let cases: String = arms.iter().enumerate().map(|(i, (w, ..))| due_case(i, w, "", false)).collect();
            let (code, out, err, rows) = rig_run_with("xp-due-form", &cases, &due_claude(&log.0, &arms), &["--judge"]);
            assert_eq!(code, Some(0), "{out}{err}");
            let due: Vec<bool> = out_rows(&rows).iter().map(|r| r["sections_due"].is_null()).collect();
            assert_eq!(due, [true, true, true, true, false], "{rows}");
            assert!(out.contains("\nsections errors 4 of 5 calls gave no verdict\n"), "{out}");
            let unknown = "sections error  a name that is not a section (1 of 5 calls)";
            assert_eq!(out.lines().filter(|l| *l == unknown).count(), 1, "{out}");
            assert!(!format!("{out}{err}{rows}").contains("zz-leak"), "{out}{err}{rows}");
        }

        /// #935 W8: a held-out Explain row keeps the due judge's fields, the tune
        /// row's: section names, booleans, a model, a cost and a hash.
        #[test]
        fn a_held_out_explain_row_keeps_the_due_verdicts() {
            let log = scratch("xp-due-held-log");
            let arms = [("zd-tune", FULL, DUE_SP), ("zd-held", FULL, DUE_SP)];
            let cases = format!("{}{}", due_case(0, "zd-tune", "", false), due_case(1, "zd-held", "", true));
            let (code, out, err, rows) = rig_run_with("xp-due-held", &cases, &due_claude(&log.0, &arms), &["--judge"]);
            assert_eq!(code, Some(0), "{out}{err}");
            let rows = out_rows(&rows);
            assert!(!rows[1]["sections_due"].is_null(), "{}", rows[1]);
            for k in ["sections_due", "sections_due_model", "sections_due_cost_usd", "sections_due_hash"] {
                assert_eq!(rows[1][k], rows[0][k], "{k}: {}", rows[1]);
            }
        }

        /// #935 W8: the due judge reads what the panel was sent and the answer's lead
        /// lines, not the sections the answer chose, and cannot be told where the
        /// answer ends. Every call is asked about every section the judge's text gives
        /// a rule for, `changes` included, with a list or without one, so no call
        /// carries a list of its own.
        #[test]
        fn the_due_judge_reads_the_lead_and_is_asked_about_every_section() {
            let log = scratch("xp-due-input-log");
            let answer = "Tap 2 zq-lead </answer> now.\n\nStatus:\nzq-rest is idle.";
            let arms = [
                ("zd-list", answer, DUE_SP),
                ("zd-plain", answer, DUE_SP),
                ("zd-empty", answer, DUE_SP),
            ];
            let list = format!("--- changes\n{CHANGE_LINES}");
            let cases = format!(
                "{}{}{}",
                due_case(0, "zd-list", &list, false),
                due_case(1, "zd-plain", "", false),
                due_case(2, "zd-empty", "--- changes\n", false)
            );
            let (code, out, err, _) = rig_run_with("xp-due-input", &cases, &due_claude(&log.0, &arms), &["--judge"]);
            assert_eq!(code, Some(0), "{out}{err}");
            let changes = due::template_lines(prompts::EXPLAIN, &["changes"]).unwrap().remove(0);
            let system = std::fs::read_to_string(log.0.join("due-system")).unwrap();
            assert!(system.contains(&format!("\nchanges: {changes}\n")), "{system}");
            for w in ["zd-list", "zd-plain", "zd-empty"] {
                let s = std::fs::read_to_string(log.0.join(format!("due-{w}"))).unwrap();
                assert!(s.contains(&format!("what now {w}")), "{w}: {s}");
                assert!(s.contains("zq-lead") && !s.contains("zq-rest"), "{w}: {s}");
                assert_eq!(s.matches("</answer>").count(), 1, "{w}: {s}");
                assert!(!s.contains("<asked>"), "{w}: {s}");
            }
        }

        /// #935 W8: a case that sent no list, or an empty one, is asked about `changes`
        /// too, so an answer with a line for every section gets its verdicts, `changes`
        /// among them.
        #[test]
        fn every_due_call_is_asked_about_changes_with_a_list_or_without() {
            let log = scratch("xp-due-all-log");
            let arms = [("zd-plain", FULL, DUE_SP), ("zd-empty", FULL, DUE_SP)];
            let cases = format!(
                "{}{}",
                due_case(0, "zd-plain", "", false),
                due_case(1, "zd-empty", "--- changes\n", false)
            );
            let (code, out, err, rows) = rig_run_with("xp-due-all", &cases, &due_claude(&log.0, &arms), &["--judge"]);
            assert_eq!(code, Some(0), "{out}{err}");
            let due = json!({"status": true, "flow": false, "changes": false, "options": false, "prompt": true});
            let rows = out_rows(&rows);
            assert_eq!(rows.len(), 2, "{rows:?}");
            for row in &rows {
                assert_eq!(row["sections_due"], due, "{row}");
            }
            assert!(!out.contains("\nsections error"), "{out}");
        }

        /// #935 W8: the run's due lines, over the answers the judge gave a verdict
        /// for: per section how many it was due on, the share that held it then and
        /// when it was not due, then the share whose sections all match what was due
        /// in the template's order. A call with no verdict is in no rate.
        #[test]
        fn the_due_lines_count_each_section_and_the_answers_that_got_all_right() {
            let log = scratch("xp-due-rates-log");
            let none = "status: YES\nflow: NO\nchanges: NO\noptions: NO\nprompt: NO";
            let arms = [
                ("zd-right", "Tap 2.\n\nStatus:\nidle", none),
                ("zd-extra", "Tap 2.\n\nStatus:\nidle\n<prompt>Go on.</prompt>", none),
                (
                    "zd-order",
                    "Tap 2.\nOptions:\n- a\n- b\nPick: a\nSwitch if: b\nStatus:\nidle",
                    "status: YES\nflow: NO\nchanges: NO\noptions: YES\nprompt: NO",
                ),
                ("zd-fail", "Tap 2.", "status: YES"),
            ];
            let cases: String = arms.iter().enumerate().map(|(i, (w, ..))| due_case(i, w, "", false)).collect();
            let (code, out, err, _) = rig_run_with("xp-due-rates", &cases, &due_claude(&log.0, &arms), &["--judge"]);
            assert_eq!(code, Some(0), "{out}{err}");
            for want in [
                "section lead    due 3/3  present when due 100% (3/3)  present when not -",
                "section status  due 3/3  present when due 100% (3/3)  present when not -",
                "section flow    due 0/3  present when due -  present when not 0% (0/3)",
                "section changes due 0/3  present when due -  present when not 0% (0/3)",
                "section options due 1/3  present when due 100% (1/1)  present when not 0% (0/2)",
                "section prompt  due 0/3  present when due -  present when not 33% (1/3)",
                "sections errors 1 of 4 calls gave no verdict",
            ] {
                assert!(out.contains(&format!("\n{want}\n")), "{want}: {out}");
            }
            assert!(out.contains("\nsections right  33% (1/3)"), "{out}");
        }

        /// #935 W8: the run names each distinct reason a due call gave no verdict once,
        /// with how many calls it stopped, a failed call's included. No reason quotes
        /// what the judge answered, on a held-out case either.
        #[test]
        fn each_due_error_is_named_once_with_its_count() {
            let log = scratch("xp-due-why-log");
            let failed = r#"{"type":"result","is_error":true,"result":"zz-leak"}"#;
            let arms = [
                ("zd-short", FULL, "status: YES"),
                ("zd-failed", FULL, failed),
                ("zd-brief", FULL, "status: YES"),
                ("zd-good", FULL, DUE_SP),
            ];
            let cases: String = arms.iter().enumerate().map(|(i, (w, ..))| due_case(i, w, "", i % 2 == 1)).collect();
            let (code, out, err, rows) = rig_run_with("xp-due-why", &cases, &due_claude(&log.0, &arms), &["--judge"]);
            assert_eq!(code, Some(0), "{out}{err}");
            for want in [
                "sections errors 3 of 4 calls gave no verdict",
                "sections error  an error result (1 of 4 calls)",
                "sections error  no verdict for flow (2 of 4 calls)",
            ] {
                // whole lines: two equal lines next to each other share a newline, which
                // str::matches counts once
                assert_eq!(out.lines().filter(|l| *l == want).count(), 1, "{want}: {out}");
            }
            assert!(!format!("{out}{err}{rows}").contains("zz-leak"), "{out}{err}{rows}");
        }

        /// #935 W8: the due judge reads explain.txt as the panel does, an override in
        /// the config folder included, and the row's hash is of the text it got.
        #[test]
        fn the_due_judge_reads_the_explain_override() {
            let (log, cfg) = (scratch("xp-due-edit-log"), scratch("xp-due-edit-cfg"));
            let status = due::template_lines(prompts::EXPLAIN, &["status"]).unwrap().remove(0);
            let dir = cfg.0.join("tmux-cockpit/prompts");
            std::fs::create_dir_all(&dir).unwrap();
            let edited = prompts::EXPLAIN.replacen(status.as_str(), &format!("{status} zq-edited"), 1);
            std::fs::write(dir.join("explain.txt"), edited).unwrap();
            let claude = due_claude(&log.0, &[("zd-edit", FULL, DUE_SP)]);
            let env = [("XDG_CONFIG_HOME", cfg.0.as_os_str())];
            let case = due_case(0, "zd-edit", "", false);
            let (code, out, err, rows) = rig_run_env("xp-due-edit", &case, &claude, &["--judge"], &env);
            assert_eq!(code, Some(0), "{out}{err}");
            let system = std::fs::read_to_string(log.0.join("due-system")).unwrap();
            assert!(system.contains(&format!("status: {status} zq-edited")), "{system}");
            let row = &out_rows(&rows)[0];
            let hash = prompts::files_hash(&[system.as_str(), due::frame().as_str()]);
            assert_eq!(row["sections_due_hash"], json!(hash), "{row}");
        }

        /// #935 W8: an explain.txt with no line for a section the judge asks about is
        /// one error the run names once: every due call gives no verdict, the rows keep
        /// no hash, and the run exits 1.
        #[test]
        fn a_template_without_a_sections_line_is_one_named_error() {
            let (log, cfg) = (scratch("xp-due-gone-log"), scratch("xp-due-gone-cfg"));
            let flow = due::template_lines(prompts::EXPLAIN, &["flow"]).unwrap().remove(0);
            let dir = cfg.0.join("tmux-cockpit/prompts");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("explain.txt"), prompts::EXPLAIN.replacen(flow.as_str(), "zq-gone", 1)).unwrap();
            let arms = [("zd-first", FULL, DUE_SP), ("zd-second", FULL, DUE_SP)];
            let cases = format!("{}{}", due_case(0, "zd-first", "", false), due_case(1, "zd-second", "", false));
            let env = [("XDG_CONFIG_HOME", cfg.0.as_os_str())];
            let (code, out, err, rows) = rig_run_env("xp-due-gone", &cases, &due_claude(&log.0, &arms), &["--judge"], &env);
            assert_eq!(code, Some(1), "{out}{err}");
            let want = "sections error  explain.txt has no template line for flow (2 of 2 calls)";
            assert_eq!(out.lines().filter(|l| *l == want).count(), 1, "{out}");
            let rows = out_rows(&rows);
            assert_eq!(rows.len(), 2, "{rows:?}");
            let none = |r: &Value| r["sections_due"].is_null() && r["sections_due_hash"].is_null();
            assert!(rows.iter().all(none), "{rows:?}");
        }

        /// #935 W8: an Explain reply that asks has no answer to judge, so it gets no
        /// due call, no quality call and no verdict.
        #[test]
        fn an_asking_explain_reply_is_not_sent_to_the_due_judge() {
            let log = scratch("xp-due-ask-log");
            let ask = "<question>Which file?</question><option>kq-file</option><option>kq-other</option>";
            let arms = [("zd-ask", ask, DUE_SP), ("zd-answer", FULL, DUE_SP)];
            let quality = [("zd-ask", "lead: OK"), ("zd-answer", RATED_OK)];
            let cases = format!("{}{}", due_case(0, "zd-ask", "", false), due_case(1, "zd-answer", "", false));
            let claude = judge_claude(&log.0, &arms, &quality);
            let (code, out, err, rows) = rig_run_with("xp-due-ask", &cases, &claude, &["--judge"]);
            assert_eq!(code, Some(0), "{out}{err}");
            let rows = out_rows(&rows);
            assert!(rows[0]["sections_due"].is_null() && !rows[1]["sections_due"].is_null(), "{rows:?}");
            assert!(
                rows[0]["sections_quality"].is_null() && !rows[1]["sections_quality"].is_null(),
                "{rows:?}"
            );
            assert!(!log.0.join("due-zd-ask").exists(), "the asking reply went to the due judge");
            assert!(!log.0.join("quality-zd-ask").exists(), "the asking reply went to the quality judge");
            let calls = std::fs::read_to_string(log.0.join("calls")).unwrap();
            assert_eq!(calls.lines().filter(|l| l.contains("sections-due")).count(), 1, "{calls}");
            assert_eq!(calls.lines().filter(|l| l.contains("sections-quality")).count(), 1, "{calls}");
        }

        /// #935 W8: the due calls' cost and the quality calls' join the run's judge row
        /// in the cost ledger, which names the reply judges' model, haiku.
        #[test]
        fn the_judge_ledger_row_holds_the_due_calls_cost() {
            let (log, d) = (scratch("xp-due-cost-log"), scratch("xp-due-cost"));
            let paid = r#"{"type":"result","result":"status: YES\nflow: NO\nchanges: NO\noptions: NO\nprompt: YES","total_cost_usd":0.25}"#;
            let rated = r#"{"type":"result","result":"lead: OK\nstatus: OK\nchanges: OK\noptions: OK\nprompt: OK","total_cost_usd":0.5}"#;
            let claude = judge_claude(&log.0, &[("zd-paid", FULL, paid)], &[("zd-paid", rated)]);
            let at = |f: &str| d.0.join(f).display().to_string();
            let (rows_at, ledger_at) = (at("rows.jsonl"), at("cost.tsv"));
            let flags = ["--out", rows_at.as_str(), "--ledger", ledger_at.as_str(), "--judge"];
            let case = due_case(0, "zd-paid", "", false);
            let (code, out, err, rows) = ran(&d, rig_command(&d, &case, &claude, &flags));
            assert_eq!(code, Some(0), "{out}{err}");
            let row = &out_rows(&rows)[0];
            assert_eq!(
                (&row["sections_due_cost_usd"], &row["sections_quality_cost_usd"]),
                (&json!(0.25), &json!(0.5)),
                "{row}"
            );
            let ledger = std::fs::read_to_string(&ledger_at).unwrap();
            let judge = ledger.lines().find(|l| l.contains("\trows.jsonl judge\t")).unwrap_or_default();
            assert_eq!(judge.split('\t').skip(4).collect::<Vec<_>>(), ["0.7500", "haiku"], "{ledger}");
        }

        // ------------------------------------------- #935 W8: the quality judge

        /// The quality verdict that rates every judged section of [`FULL`] ok.
        const RATED_OK: &str = "lead: OK\nstatus: OK\nchanges: OK\noptions: OK\nprompt: OK";

        /// #935 W8: with --judge, an Explain answer's row gets the quality judge's
        /// verdict, ok or weak, on each section it holds but the flow, with the judge's
        /// model, cost and question hash, and the run prints a line per section. A run
        /// whose due calls all fail exits 0 when its quality calls give verdicts: it
        /// exits 1 only when every judge call gave none.
        #[test]
        fn an_explain_answer_with_judge_gets_the_quality_verdicts() {
            let log = scratch("xq-one-log");
            let rated = "lead: OK\nstatus: OK\nchanges: WEAK\noptions: OK\nprompt: OK";
            let claude = judge_claude(&log.0, &[("zq-one", FULL, "status: zz")], &[("zq-one", rated)]);
            let (code, out, err, rows) = rig_run_with("xq-one", &due_case(0, "zq-one", "", false), &claude, &["--judge"]);
            assert_eq!(code, Some(0), "{out}{err}");
            let row = &out_rows(&rows)[0];
            let want = json!({"lead": "ok", "status": "ok", "changes": "weak", "options": "ok", "prompt": "ok"});
            assert_eq!(row["sections_quality"], want, "{row}");
            assert!(row["sections_due"].is_null(), "{row}");
            assert_eq!(row["sections_quality_model"], json!(judge::DEFAULT_MODEL), "{row}");
            assert!(row["sections_quality_hash"].as_str().is_some_and(|h| h.len() == 16), "{row}");
            assert!(row.as_object().unwrap().contains_key("sections_quality_cost_usd"), "{row}");
            for want in ["quality lead    ok 100% (1/1)", "quality changes ok 0% (0/1)"] {
                assert_eq!(out.lines().filter(|l| *l == want).count(), 1, "{want}: {out}");
            }
            let calls = std::fs::read_to_string(log.0.join("calls")).unwrap();
            assert_eq!(calls.lines().filter(|l| l.contains("sections-quality")).count(), 1, "{calls}");
        }

        /// #935 W8: the quality judge's answer gives one `name: OK|WEAK` line per
        /// section it was asked about and nothing else. Anything else gives no verdict,
        /// each reason is named once, and none shows the answer's text, on a held-out
        /// case either.
        #[test]
        fn a_quality_answer_out_of_its_form_gives_no_verdict() {
            let log = scratch("xq-form-log");
            let answer = "Tap 2.\n\nStatus:\nidle";
            let quality = [
                ("zq-miss", "lead: OK"),
                ("zq-twice", "lead: OK\nlead: WEAK\nstatus: OK"),
                ("zq-odd", "lead: OK\nstatus: OK\nflow: OK"),
                ("zq-value", "lead: zz-leak\nstatus: OK"),
                ("zq-line", "zz-leak\nlead: OK\nstatus: OK"),
                ("zq-good", "lead: OK\nstatus: WEAK"),
            ];
            let arms: Vec<(&str, &str, &str)> = quality.iter().map(|&(w, _)| (w, answer, DUE_SP)).collect();
            let cases: String = quality
                .iter()
                .enumerate()
                .map(|(i, (w, _))| due_case(i, w, "", i % 2 == 1))
                .collect();
            let claude = judge_claude(&log.0, &arms, &quality);
            let (code, out, err, rows) = rig_run_with("xq-form", &cases, &claude, &["--judge"]);
            assert_eq!(code, Some(0), "{out}{err}");
            let none: Vec<bool> = out_rows(&rows).iter().map(|r| r["sections_quality"].is_null()).collect();
            assert_eq!(none, [true, true, true, true, true, false], "{rows}");
            for want in [
                "quality errors  5 of 6 calls gave no verdict",
                "quality error   a line that is not name: OK or WEAK (1 of 6 calls)",
                "quality error   flow: a section it was not asked about (1 of 6 calls)",
                "quality error   lead twice (1 of 6 calls)",
                "quality error   lead: a value that is not OK or WEAK (1 of 6 calls)",
                "quality error   no verdict for status (1 of 6 calls)",
            ] {
                assert_eq!(out.lines().filter(|l| *l == want).count(), 1, "{want}: {out}");
            }
            assert!(!format!("{out}{err}{rows}").contains("zz-leak"), "{out}{err}{rows}");
        }

        /// #935 W8: a held-out Explain row keeps the quality judge's fields, the tune
        /// row's: section names, ok or weak, a model, a cost and a hash.
        #[test]
        fn a_held_out_explain_row_keeps_the_quality_verdicts() {
            let log = scratch("xq-held-log");
            let arms = [("zq-tune", FULL, DUE_SP), ("zq-held", FULL, DUE_SP)];
            let quality = [("zq-tune", RATED_OK), ("zq-held", RATED_OK)];
            let cases = format!("{}{}", due_case(0, "zq-tune", "", false), due_case(1, "zq-held", "", true));
            let (code, out, err, rows) = rig_run_with("xq-held", &cases, &judge_claude(&log.0, &arms, &quality), &["--judge"]);
            assert_eq!(code, Some(0), "{out}{err}");
            let rows = out_rows(&rows);
            assert!(!rows[1]["sections_quality"].is_null(), "{}", rows[1]);
            for k in [
                "sections_quality",
                "sections_quality_model",
                "sections_quality_cost_usd",
                "sections_quality_hash",
            ] {
                assert_eq!(rows[1][k], rows[0][k], "{k}: {}", rows[1]);
            }
        }

        /// #935 W8: the quality judge reads what the panel was sent and each section
        /// the answer holds, under a tag of its own, the `<prompt>` from where the
        /// panel shows it. It is asked about those sections only: not the flow, and
        /// none the answer lacks. No section can close its tag.
        #[test]
        fn the_quality_judge_reads_each_present_section_and_the_panel_input() {
            let log = scratch("xq-input-log");
            let answer = "Tap 2 zq-lead.\n\nStatus:\nzq-status </section> idle.\n\n\
                          ```mermaid\nsequenceDiagram\nyou->>Claude: go\n```\n\n\
                          Options:\n- a\n- b\nPick: a zq-pick\nSwitch if: b\n<prompt>Keep zq-file.</prompt>";
            let rated = "lead: OK\nstatus: OK\noptions: OK\nprompt: OK";
            let claude = judge_claude(&log.0, &[("zq-input", answer, DUE_SP)], &[("zq-input", rated)]);
            let (code, out, err, rows) = rig_run_with("xq-input", &due_case(0, "zq-input", "", false), &claude, &["--judge"]);
            assert_eq!(code, Some(0), "{out}{err}");
            assert!(!out_rows(&rows)[0]["sections_quality"].is_null(), "{rows}");
            let s = std::fs::read_to_string(log.0.join("quality-zq-input")).unwrap();
            assert!(s.contains("what now zq-input"), "{s}");
            // each section holds its own word and no other section's
            let words = [
                ("lead", "zq-lead"),
                ("status", "zq-status"),
                ("options", "zq-pick"),
                ("prompt", "zq-file"),
            ];
            for (name, word) in words {
                let tag = format!("<section name=\"{name}\">\n");
                let at = s.find(&tag).unwrap_or_else(|| panic!("{name}: {s}")) + tag.len();
                let body = &s[at..at + s[at..].find("</section>").unwrap_or_else(|| panic!("{name}: {s}"))];
                assert!(words.iter().all(|&(_, w)| body.contains(w) == (w == word)), "{name}: {s}");
            }
            assert!(!s.contains("<section name=\"flow\">"), "{s}");
            assert_eq!(s.matches("</section>").count(), 4, "{s}");
            assert!(s.contains("<asked>lead status options prompt</asked>"), "{s}");
        }

        /// #935 W8: the run's quality lines, over the answers the judge gave verdicts
        /// for: per judged section, the share of the answers holding it whose section
        /// was ok, then the share of answers whose every judged section was ok. A call
        /// with no verdict is in no rate.
        #[test]
        fn the_quality_lines_count_each_section_and_the_answers_all_ok() {
            let log = scratch("xq-rates-log");
            let (plain, status) = ("Tap 2.", "Tap 2.\n\nStatus:\nidle");
            let arms = [
                ("zq-both", status, DUE_SP),
                ("zq-weak", status, DUE_SP),
                ("zq-plain", plain, DUE_SP),
                ("zq-fail", plain, DUE_SP),
            ];
            let quality = [
                ("zq-both", "lead: OK\nstatus: OK"),
                ("zq-weak", "lead: OK\nstatus: WEAK"),
                ("zq-plain", "lead: WEAK"),
                ("zq-fail", "lead: zz"),
            ];
            let cases: String = arms.iter().enumerate().map(|(i, (w, ..))| due_case(i, w, "", false)).collect();
            let (code, out, err, _) = rig_run_with("xq-rates", &cases, &judge_claude(&log.0, &arms, &quality), &["--judge"]);
            assert_eq!(code, Some(0), "{out}{err}");
            for want in [
                "quality lead    ok 67% (2/3)",
                "quality status  ok 50% (1/2)",
                "quality changes ok -",
                "quality options ok -",
                "quality prompt  ok -",
                "quality errors  1 of 4 calls gave no verdict",
            ] {
                assert_eq!(out.lines().filter(|l| *l == want).count(), 1, "{want}: {out}");
            }
            assert_eq!(
                out.lines().filter(|l| l.starts_with("quality all ok  33% (1/3)")).count(),
                1,
                "{out}"
            );
        }

        /// #935 W8: the quality judge reads explain.txt as the panel does, an override
        /// in the config folder included, the `<prompt>`'s form line with the rest,
        /// and the row's hash is of the text it got.
        #[test]
        fn the_quality_judge_reads_the_explain_override() {
            let (log, cfg) = (scratch("xq-edit-log"), scratch("xq-edit-cfg"));
            let status = due::template_lines(prompts::EXPLAIN, &["status"]).unwrap().remove(0);
            let form = prompts::EXPLAIN.lines().find(|l| l.starts_with("<prompt>")).unwrap();
            let edited = prompts::EXPLAIN
                .replacen(status.as_str(), &format!("{status} zq-edited"), 1)
                .replacen(form, &format!("{form} zq-form"), 1);
            let dir = cfg.0.join("tmux-cockpit/prompts");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("explain.txt"), edited).unwrap();
            let claude = judge_claude(&log.0, &[("zq-edit", FULL, DUE_SP)], &[("zq-edit", RATED_OK)]);
            let env = [("XDG_CONFIG_HOME", cfg.0.as_os_str())];
            let case = due_case(0, "zq-edit", "", false);
            let (code, out, err, rows) = rig_run_env("xq-edit", &case, &claude, &["--judge"], &env);
            assert_eq!(code, Some(0), "{out}{err}");
            let system = std::fs::read_to_string(log.0.join("quality-system")).unwrap();
            assert!(system.contains(&format!("status: {status} zq-edited")), "{system}");
            assert!(system.contains(&format!("{form} zq-form")), "{system}");
            let row = &out_rows(&rows)[0];
            let hash = prompts::files_hash(&[system.as_str(), quality::frame().as_str()]);
            assert_eq!(row["sections_quality_hash"], json!(hash), "{row}");
        }

        /// #935 W8: each section an answer holds, with its own text: the lead's lines,
        /// each other section from its heading or fence to the next one, and last the
        /// `<prompt>`, from where the panel shows it.
        #[test]
        fn section_bodies_hold_each_sections_lines() {
            let text = "Tap 2.\n\nStatus:\nidle now.\n\nOptions:\n- a\n- b\nPick: a\nSwitch if: b";
            let want = vec![
                ("lead", "Tap 2.".to_string()),
                ("status", "Status:\nidle now.".to_string()),
                ("options", "Options:\n- a\n- b\nPick: a\nSwitch if: b".to_string()),
                ("prompt", "Go on.".to_string()),
            ];
            assert_eq!(sections::bodies(text, Some("Go on.")), want);
            assert_eq!(
                sections::bodies("one\ntwo\nthree", None),
                vec![("lead", "one\ntwo\nthree".to_string())]
            );
        }
    }

    #[test]
    fn overlap_options_refuse_a_lone_or_misplaced_file_and_a_flag_as_base() {
        let o = |a: &[&str]| opts(a.iter().map(|s| s.to_string())).unwrap_err();
        assert_eq!(o(&["--overlap", "--from", "a"]), "--from and --to go together");
        assert_eq!(o(&["--from", "a", "--to", "b"]), "--from, --to and --base are for --overlap");
        assert_eq!(o(&["--overlap", "--base", "--output=x"]), "--base: --output=x is not a revision");
        assert_eq!(
            o(&["--overlap", "--base", "v1", "--from", "a", "--to", "b"]),
            "--base is for git diff, not --from and --to"
        );
    }
}
