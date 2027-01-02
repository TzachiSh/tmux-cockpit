//! unseen (#3482): the plugin that notes on a pane whether the person has an answer there that they have not looked at,
//! [`UNSEEN`], for the board to show once the agent lies finished for long. It runs beside pane-state and writes no state.
//!
//! - UserPromptSubmit: who began the turn ([`Began`]). A turn is another agent's when its message began it, or cockpit's word
//!   that messages wait, or a helper or a command that such a turn started. [`ASKED`] then holds `agent`. Any other turn is the person's, also one
//!   nobody can tell of, so that no answer is lost: it holds nothing. The person's prompt takes the mark off. Another agent's
//!   message that comes into the person's running turn leaves it theirs.
//! - PostToolUse, PostToolBatch: an answer to a question or a plan, or a call that the person refused, is their word in
//!   another agent's turn, which is theirs from then on. A queued review that a Stop hands over is too (review_gate.rs). What an
//!   agent's turn started goes to [`TASKS`]. It stays there after the turn, as a helper reports again under its id, until a turn of
//!   the person's writes to that helper.
//! - Stop: the person's turn sets the mark to its second, unless they look at the pane ([`looks`]). An agent's turn leaves the
//!   mark as it is, as an older answer of the person's may be unseen. The board reads it only while the pane is done.
//! - SessionStart of a new conversation drops all three. One that goes on, as after an account switch, keeps them.
//!
//! Opening the pane takes the mark off too (`@cockpit_opened_mark` in cockpit.tmux), and so does the board.
use crate::hook::event::{Began, Body, Event, HookEvent, PostToolUse};
use crate::hook::plugin::{Cap, Ctx, Effects, Grant, Plugin, Scope};
use crate::hook::subs;
use crate::panestate::Caller;

/// The unix second at which the last turn of the person's ended, while they have not looked at the pane since.
pub const UNSEEN: &str = "@cockpit_unseen";
/// `agent` while the turn is another agent's work, else unset.
const ASKED: &str = "@cockpit_asked";
/// The helpers and commands that agents' turns started, a space before each: its id, for a helper with a name `<id>/<name>`. The
/// same with a `=` after it is the person's since, and of two entries the last one counts ([`agents_own`]).
const TASKS: &str = "@cockpit_agent_tasks";

/// The most bytes of [`TASKS`]. A prompt drops the oldest past it, and what is not there is the person's.
const TASKS_MAX: usize = 1000;
/// The seconds after a key in which the person still sits at the terminal. A phone that lies on the table shows its pane
/// all day, and a terminal that tells tmux nothing of its focus always counts as focused.
pub(crate) const AT_KEYS: u64 = 10 * 60;

/// cockpit's own mod. Its prompt says that messages of other agents wait.
const MOD: &str = "cockpit-events";

const PANE: &[Cap] = &[Cap::State(Scope::PaneOpts)];

#[rustfmt::skip]
static GRANTS: &[Grant] = &[
    Grant { event: Event::SessionStart, matcher: None, caps: PANE },
    Grant { event: Event::UserPromptSubmit, matcher: None, caps: PANE },
    Grant { event: Event::PostToolUse, matcher: None, caps: PANE },
    Grant { event: Event::PostToolBatch, matcher: None, caps: PANE },
    Grant { event: Event::Stop, matcher: None, caps: PANE },
];

const READ: &str =
    "#{pane_id}\u{1f}#{@panestate}\u{1f}#{@cockpit_asked}\u{1f}#{@cockpit_unseen}\u{1f}#{@panestate_ask}\u{1f}#{@cockpit_agent_tasks}";

/// The plugin, with no state of its own.
pub struct Unseen;

impl Plugin for Unseen {
    fn name(&self) -> &'static str {
        "unseen"
    }

    fn grants(&self) -> &'static [Grant] {
        GRANTS
    }

    fn reads(&self, _: Event) -> Option<&'static str> {
        Some(READ)
    }

    fn on(&self, ev: &HookEvent, cx: &Ctx) -> Result<Effects, ()> {
        let Some((pane, said)) = cx.pane.zip(cx.said).and_then(|(p, s)| Some((p, crate::data::pane_answer(p, s)?))) else {
            return Ok(Effects::default());
        };
        let mut f = said.splitn(5, '\u{1f}');
        let mut next = || f.next().unwrap_or("");
        let had = Had {
            state: next(),
            agents: next() == "agent",
            unseen: !next().is_empty(),
            asks: next(),
            tasks: next(),
        };
        let looked = || crate::data::tmux_said(&["list-clients", "-F", CLIENT]).is_ok_and(|l| looks(&l, pane, cx.now));
        Ok(Effects {
            tmux: plan(pane, &ev.body, &had, cx.now, looked),
            ..Effects::default()
        })
    }
}

/// What the pane held before the event.
struct Had<'a> {
    state: &'a str,
    /// its turn is another agent's work
    agents: bool,
    unseen: bool,
    /// its open asks, as [`crate::panestate::ASKS_OPEN`] has them
    asks: &'a str,
    tasks: &'a str,
}

/// The call that makes the running turn of `pane` the person's, for words of theirs that no prompt's hook tells of.
pub(super) fn persons(pane: &str) -> Vec<String> {
    ["set-option", "-pqu", "-t", pane, ASKED].map(String::from).into()
}

/// The entry of `tasks`, as [`TASKS`] has them, that says the helper or command `id`, an id or a name, is another agent's work: an
/// agent's turn started it, and no turn of the person's wrote to it since. None for one that is the person's or is not there.
fn agents_own<'a>(tasks: &'a str, id: &str) -> Option<&'a str> {
    let last = tasks.rsplit(' ').find(|t| t.trim_end_matches('=').split('/').any(|n| n == id));
    last.filter(|t| !t.ends_with('='))
}

fn plan(pane: &str, ev: &Body, had: &Had, now: u64, looked: impl FnOnce() -> bool) -> Vec<Vec<String>> {
    let call = |words: &[&str]| words.iter().map(|w| w.to_string()).collect::<Vec<_>>();
    let set = |name: &str, v: &str| call(&["set-option", "-pq", "-t", pane, name, v]);
    let unset = |name: &str| call(&["set-option", "-pqu", "-t", pane, name]);
    // added by tmux, as two calls of one turn can end at once
    let add = |it: &str| call(&["set-option", "-pqa", "-t", pane, TASKS, &format!(" {it}")]);
    match ev {
        Body::SessionStart(e) if matches!(e.source, Some("startup" | "clear")) => [UNSEEN, ASKED, TASKS].map(unset).into(),
        Body::UserPromptSubmit(e) => {
            let began = e.began();
            let theirs = |id: &str| agents_own(had.tasks, id).is_some();
            let agents = match &began {
                Began::Session | Began::Plugin(MOD) => true,
                Began::Helpers(ids) => ids.iter().all(|i| theirs(i)),
                Began::Task(id) => theirs(id),
                Began::NoFrame | Began::Unread | Began::Plugin(_) => false,
            };
            let running = matches!(had.state, "running" | "needs-input");
            let mut all = Vec::new();
            if agents && !had.agents && !running {
                all.push(set(ASKED, "agent"));
            }
            if !agents && had.agents {
                all.push(persons(pane));
            }
            if began == Began::NoFrame && had.unseen {
                all.push(unset(UNSEEN));
            }
            if had.tasks.len() > TASKS_MAX {
                let cut = had.tasks.len() - TASKS_MAX;
                let kept = had.tasks.char_indices().find(|&(i, c)| i >= cut && c == ' ');
                all.push(set(TASKS, kept.map_or("", |(i, _)| &had.tasks[i..])));
            }
            all
        }
        Body::PostToolUse(e) => {
            let agents = match &e.caller {
                Caller::Main => had.agents,
                Caller::Agent(id) => agents_own(had.tasks, id).is_some(),
                Caller::Refused => false,
            };
            let ids = started(e);
            let mut all = Vec::new();
            if agents {
                // an agent's message takes no helper over, as its answer to the person may still be on its way
                all.extend((!ids.is_empty()).then(|| add(&ids.join("/"))));
            } else {
                let to = e.tool_input.as_ref().and_then(|i| i.to);
                let to = to.map(|t| t.split_once(" [").map_or(t, |(name, _)| name));
                let was = ids.into_iter().chain(to).find_map(|i| agents_own(had.tasks, i));
                all.extend(was.map(|w| add(&format!("{w}="))));
            }
            if had.agents && matches!(e.tool_name, Some("AskUserQuestion" | "ExitPlanMode")) {
                all.push(persons(pane));
            }
            all
        }
        // an ask that is still open as its batch is over was refused, and no other hook tells so
        Body::PostToolBatch(e) => {
            let by = match &e.caller {
                Caller::Main => "",
                Caller::Agent(id) => id,
                Caller::Refused => return Vec::new(),
            };
            if !had.asks.split('|').any(|a| a.split_once('/').is_some_and(|(id, _)| id == by)) {
                return Vec::new();
            }
            let was = agents_own(had.tasks, by).map(|w| add(&format!("{w}=")));
            was.into_iter().chain(had.agents.then(|| persons(pane))).collect()
        }
        // who looks is asked only where it changes something
        Body::Stop(_) if had.agents && !had.unseen => Vec::new(),
        Body::Stop(_) => match (looked(), had.agents) {
            (true, _) if had.unseen => vec![unset(UNSEEN)],
            (false, false) => vec![set(UNSEEN, &now.to_string())],
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// What a tool call left running: a command's id, a subagent's, or a teammate's and its name, which its messages give.
fn started<'a>(e: &PostToolUse<'a>) -> Vec<&'a str> {
    let Some(r) = e.tool_response.as_ref() else {
        return Vec::new();
    };
    let agent = subs::agent(e).and(r.agent_id);
    let name = agent.and(r.name);
    [r.background_task_id, agent, name].into_iter().flatten().collect()
}

/// What [`looks`] reads of each terminal.
const CLIENT: &str = "#{pane_id} #{client_activity} #{client_flags}";

/// Whether the person looks at `pane` by `list`, one line of [`CLIENT`] a terminal: it is in front in a terminal with the
/// focus, where they pressed a key in the last [`AT_KEYS`] seconds. tmux's `client_activity` moves with keys, the mouse and the
/// focus, and not with what a pane prints.
fn looks(list: &str, pane: &str, now: u64) -> bool {
    list.lines().any(|l| {
        let mut f = l.splitn(3, ' ');
        let (at, key, flags) = (f.next(), f.next().and_then(|k| k.parse::<u64>().ok()), f.next().unwrap_or(""));
        let has = |w: &str| flags.split(',').any(|f| f == w);
        at == Some(pane) && has("focused") && !has("control-mode") && key.is_some_and(|k| now.saturating_sub(k) < AT_KEYS)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hook::{Verb, event};
    use std::collections::HashMap;

    /// A pane, its options as the plugin's calls leave them.
    #[derive(Default)]
    struct Pane(HashMap<String, String>);

    impl Pane {
        fn get(&self, n: &str) -> &str {
            self.0.get(n).map_or("", String::as_str)
        }

        fn hook(&mut self, verb: Verb, json: &str, looked: bool) {
            let ev = event::read(verb, json.as_bytes()).unwrap();
            let had = Had {
                state: self.get("@panestate"),
                agents: self.get(ASKED) == "agent",
                unseen: !self.get(UNSEEN).is_empty(),
                asks: self.get("@panestate_ask"),
                tasks: self.get(TASKS),
            };
            for c in plan("%1", &ev.body, &had, 100, || looked) {
                match (c[1].as_str(), &c[4..]) {
                    ("-pqu", [n]) => drop(self.0.remove(n)),
                    ("-pq", [n, v]) => drop(self.0.insert(n.clone(), v.clone())),
                    ("-pqa", [n, v]) => self.0.entry(n.clone()).or_default().push_str(v),
                    _ => panic!("{c:?}"),
                }
            }
        }

        fn prompt(&mut self, text: &str) {
            let p = serde_json::json!({"hook_event_name": "UserPromptSubmit", "prompt": text});
            self.hook(Verb::Session, &p.to_string(), false);
            self.0.insert("@panestate".into(), "running".into());
        }

        fn starts(&mut self, tool: &str, response: &str) {
            let p = format!(r#"{{"hook_event_name":"PostToolUse","tool_name":"{tool}","tool_input":{{}},"tool_response":{response}}}"#);
            self.hook(Verb::PostTool, &p, false);
        }

        fn writes_to(&mut self, to: &str) {
            let p = format!(
                r#"{{"hook_event_name":"PostToolUse","tool_name":"SendMessage","tool_input":{{"to":"{to}"}},"tool_response":{{}}}}"#
            );
            self.hook(Verb::PostTool, &p, false);
        }

        fn stop(&mut self, looked: bool) {
            self.hook(Verb::SubReconcile, r#"{"hook_event_name":"Stop"}"#, looked);
            self.0.insert("@panestate".into(), "done".into());
        }

        fn unseen(&self) -> bool {
            !self.get(UNSEEN).is_empty()
        }
    }

    const PEER: &str = "Another Claude session sent a message:\n<cross-session-message from=\"uds:/x.sock\" from-name=\"Lead\">\nGo on.\n</cross-session-message>";

    const WAITS: &str = "The cockpit-events plugin sent a message:\n2 messages wait.";

    fn helper(id: &str) -> String {
        format!("Another Claude session sent a message:\n<agent-message from=\"{id}\">\nDone.\n</agent-message>")
    }

    fn mate(name: &str) -> String {
        format!("<teammate-message teammate_id=\"{name}\" color=\"blue\">\nDone.\n</teammate-message>")
    }

    fn mates(names: &[&str]) -> String {
        let all: Vec<String> = names.iter().map(|n| mate(n)).collect();
        format!("Another Claude session sent a message:\n{}", all.join("\n\n"))
    }

    fn ended(id: &str) -> String {
        format!("<task-notification>\n<task-id>{id}</task-id>\n<status>completed</status>\n</task-notification>")
    }

    /// Main flow: an answer the person has not looked at is marked, whatever began the turn, and work that
    /// another agent asked for is not.
    #[test]
    fn a_turn_counts_as_its_askers_and_an_unseen_answer_is_marked() {
        // the turns that start the tasks, by the person or by another agent
        for (first, theirs) in [("do it", true), (PEER, false)] {
            let after = |prompt: &str| {
                let mut p = Pane::default();
                p.prompt(first);
                p.starts("Bash", r#"{"backgroundTaskId":"b1"}"#);
                p.starts("Agent", r#"{"status":"async_launched","agentId":"a1"}"#);
                p.starts("Agent", r#"{"status":"teammate_spawned","agentId":"t1","name":"Ann"}"#);
                p.starts("Agent", r#"{"status":"teammate_spawned","agentId":"t2","name":"Bob"}"#);
                p.stop(true);
                p.prompt(prompt);
                p.stop(false);
                p.unseen()
            };
            let went_on = [ended("b1"), ended("a1"), helper("a1"), mates(&["Ann"]), mates(&["Ann", "Bob"])];
            for t in &went_on {
                assert_eq!(after(t), theirs, "{first}: {t}");
            }
            let not_sure = [
                ended("zz"),
                helper("zz"),
                mates(&["Ann", "Zed"]),
                "<task-notification>\n<status>completed</status>".into(),
                "The other-mod plugin sent a message:\nlook".into(),
                "/loop 5m look".into(),
                "next".into(),
            ];
            for t in &not_sure {
                assert!(after(t), "{first}: {t}");
            }
            for t in [PEER, WAITS] {
                assert!(!after(t), "{first}: {t}");
            }
        }
        // looked at as it ended
        let mut p = Pane::default();
        p.prompt("do it");
        p.stop(true);
        assert!(!p.unseen());
        // the person's answer stays unseen under another agent's turn, until their next prompt
        p.prompt("do it");
        p.stop(false);
        p.prompt(PEER);
        p.stop(false);
        assert!(p.unseen());
        p.prompt("thanks");
        assert!(!p.unseen());
        // a message into the person's running turn, and their prompt into another agent's
        p.prompt(PEER);
        p.stop(false);
        assert!(p.unseen());
        for (source, kept) in [("resume", true), ("compact", true), ("clear", false)] {
            p.hook(
                Verb::Session,
                &format!(r#"{{"hook_event_name":"SessionStart","source":"{source}"}}"#),
                false,
            );
            assert_eq!(p.unseen(), kept, "{source}");
        }
        p.prompt(PEER);
        p.prompt("and this");
        p.stop(false);
        assert!(p.unseen());
        // the person's word in another agent's turn, with no prompt: an answer, and a call they refuse or not
        let answered = include_str!("../../../../tests/fixtures/hook-payloads/asks-question-answered.json");
        for (json, ask, theirs) in [
            (answered, "", true),
            (r#"{"hook_event_name":"PostToolBatch"}"#, "/Bash git|", true),
            (r#"{"hook_event_name":"PostToolBatch"}"#, "a9/Bash git|", false),
        ] {
            let mut p = Pane::default();
            p.prompt(PEER);
            p.0.insert("@panestate_ask".into(), ask.into());
            p.hook(if json == answered { Verb::PostTool } else { Verb::ToolBatch }, json, false);
            p.stop(false);
            assert_eq!(p.unseen(), theirs, "{ask}");
        }
    }

    /// A helper that another agent's turn started is the person's once a turn of theirs writes to it, and an agent's message
    /// takes none over.
    #[test]
    fn a_helper_is_the_persons_once_they_write_to_it() {
        let spawned = |id: &str| format!(r#"{{"status":"teammate_spawned","agentId":"{id}","name":"Ann"}}"#);
        let after = |first: &str, then: &dyn Fn(&mut Pane), report: &str| {
            let mut p = Pane::default();
            p.prompt(first);
            p.starts("Agent", &spawned("t1"));
            p.stop(true);
            then(&mut p);
            p.stop(true);
            p.prompt(report);
            p.stop(false);
            p.unseen()
        };
        let asks = |by: &'static str, to: &'static str| {
            move |p: &mut Pane| {
                p.prompt(by);
                p.writes_to(to);
            }
        };
        for report in [mates(&["Ann"]), helper("t1")] {
            assert!(!after(PEER, &|p| p.prompt("something else"), &report));
            for to in ["Ann", "Ann [3fa9c1]", "t1"] {
                assert!(after(PEER, &asks("ask Ann", to), &report), "{to}");
            }
            assert!(!after(PEER, &asks(PEER, "Ann"), &report));
            assert!(after("do it", &asks(PEER, "Ann"), &report));
        }
        // a new one of the person's with that name, and one of another agent's after it
        let new = |by: &'static str| {
            move |p: &mut Pane| {
                p.prompt(by);
                p.starts("Agent", &spawned("t2"));
            }
        };
        assert!(after(PEER, &new("do it"), &mates(&["Ann"])));
        assert!(!after("do it", &new(PEER), &mates(&["Ann"])));
    }

    #[test]
    fn the_person_looks_where_they_pressed_a_key_lately() {
        let looks = |l: &str| looks(l, "%1", 1000);
        assert!(looks("%2 999 attached,focused,UTF-8\n%1 401 attached,focused,UTF-8"));
        for l in [
            "",
            "%1 400 attached,focused",
            "%1 999 attached",
            "%11 999 attached,focused",
            "%1 999 attached,focused,control-mode",
        ] {
            assert!(!looks(l), "{l}");
        }
    }
}
