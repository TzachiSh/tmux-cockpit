//! unseen (#3482): the plugin that notes on a pane whether the person has an answer there that they have not looked at,
//! [`UNSEEN`], for the board to show once the agent lies finished for long. It runs beside pane-state and writes no state.
//!
//! - UserPromptSubmit: who began the turn ([`Began`]). A turn is another agent's when its message began it, or a helper or
//!   a command that such a turn started. [`ASKED`] then holds `agent`. Any other turn is the person's, also one
//!   nobody can tell of, so that no answer is lost: it holds nothing. The person's prompt takes the mark off. Another agent's
//!   message that comes into the person's running turn leaves it theirs.
//! - PostToolUse: the ids of what an agent's turn started go to [`TASKS`]. They stay after its end, as a helper reports
//!   again under its id.
//! - Stop: the person's turn sets the mark to its second, unless they look at the pane ([`looks`]). An agent's turn leaves the
//!   mark as it is, as an older answer of the person's may be unseen. The board reads it only while the pane is done.
//! - SessionStart of a new conversation drops all three. One that goes on, as after an account switch, keeps them.
//!
//! Opening the pane takes the mark off too (`@cockpit_opened_mark` in cockpit.tmux), and so does the board.
use crate::hook::event::{Body, Event, HookEvent, PostToolUse};
use crate::hook::plugin::{Cap, Ctx, Effects, Grant, Plugin, Scope};
use crate::hook::subs::{self, plain_id_str};

/// The unix second at which the last turn of the person's ended, while they have not looked at the pane since.
pub const UNSEEN: &str = "@cockpit_unseen";
/// `agent` while the turn is another agent's work, else unset.
const ASKED: &str = "@cockpit_asked";
/// The ids of the helpers and commands that agents' turns started, a space before each.
const TASKS: &str = "@cockpit_agent_tasks";

/// The most bytes of [`TASKS`]. A prompt drops the oldest past it.
const TASKS_MAX: usize = 1000;
/// The seconds after a key in which the person still sits at the terminal. A phone that lies on the table shows its pane
/// all day, and a terminal that tells tmux nothing of its focus always counts as focused.
const AT_KEYS: u64 = 10 * 60;

const PANE: &[Cap] = &[Cap::State(Scope::PaneOpts)];

#[rustfmt::skip]
static GRANTS: &[Grant] = &[
    Grant { event: Event::SessionStart, matcher: None, caps: PANE },
    Grant { event: Event::UserPromptSubmit, matcher: None, caps: PANE },
    Grant { event: Event::PostToolUse, matcher: None, caps: PANE },
    Grant { event: Event::Stop, matcher: None, caps: PANE },
];

const READ: &str = "#{pane_id}\u{1f}#{@panestate}\u{1f}#{@cockpit_asked}\u{1f}#{@cockpit_unseen}\u{1f}#{@cockpit_agent_tasks}";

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
        let mut f = said.splitn(4, '\u{1f}');
        let mut next = || f.next().unwrap_or("");
        let had = Had {
            state: next(),
            agents: next() == "agent",
            unseen: !next().is_empty(),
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
    tasks: &'a str,
}

fn plan(pane: &str, ev: &Body, had: &Had, now: u64, looked: impl FnOnce() -> bool) -> Vec<Vec<String>> {
    let call = |words: &[&str]| words.iter().map(|w| w.to_string()).collect::<Vec<_>>();
    let set = |name: &str, v: &str| call(&["set-option", "-pq", "-t", pane, name, v]);
    let unset = |name: &str| call(&["set-option", "-pqu", "-t", pane, name]);
    match ev {
        Body::SessionStart(e) if matches!(e.source, Some("startup" | "clear")) => [UNSEEN, ASKED, TASKS].map(unset).into(),
        Body::UserPromptSubmit(e) => {
            let began = e.prompt.map_or(Began::Person, |p| began(p.get()));
            let agents = match &began {
                Began::Person => false,
                Began::Agent => true,
                Began::Tasks(ids) => ids.iter().all(|i| had.tasks.split(' ').any(|t| t == *i)),
            };
            let running = matches!(had.state, "running" | "needs-input");
            let mut all = Vec::new();
            if agents && !had.agents && !running {
                all.push(set(ASKED, "agent"));
            }
            if !agents && had.agents {
                all.push(unset(ASKED));
            }
            if began == Began::Person && had.unseen {
                all.push(unset(UNSEEN));
            }
            if had.tasks.len() > TASKS_MAX {
                let cut = had.tasks.len() - TASKS_MAX;
                let kept = had.tasks.char_indices().find(|&(i, c)| i >= cut && c == ' ');
                all.push(set(TASKS, kept.map_or("", |(i, _)| &had.tasks[i..])));
            }
            all
        }
        Body::PostToolUse(e) if had.agents => {
            let ids = started(e);
            let ids: String = ids.iter().map(|i| format!(" {i}")).collect();
            // added by tmux, as two calls of one turn can end at once
            let add = (!ids.is_empty()).then(|| call(&["set-option", "-pqa", "-t", pane, TASKS, &ids]));
            add.into_iter().collect()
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

/// Who began a turn, by the frame Claude Code puts a prompt in that no person typed.
#[derive(Debug, PartialEq, Eq)]
enum Began<'a> {
    /// The person, or nobody can tell.
    Person,
    /// Another agent's message.
    Agent,
    /// What a turn of this pane started, by id: helpers' reports or a command's end.
    Tasks(Vec<&'a str>),
}

/// The first line of a prompt with other agents' messages, as JSON holds it.
const FROM_AGENTS: &str = "\"Another Claude session sent a message:\\n";

/// Who began the turn of `prompt`, its raw JSON string.
fn began(prompt: &str) -> Began<'_> {
    let ids = |open: &str, close: &str| -> Option<Vec<&str>> {
        let ids = prompt
            .split(open)
            .skip(1)
            .map(|s| s.split_once(close).and_then(|(id, _)| plain_id_str(id)));
        ids.collect::<Option<Vec<_>>>().filter(|v| !v.is_empty())
    };
    let tasks = if let Some(rest) = prompt.strip_prefix(FROM_AGENTS) {
        if rest.starts_with("<cross-session-message ") {
            return Began::Agent;
        } else if rest.starts_with("<agent-message ") {
            ids("\\n<agent-message from=\\\"", "\\\"")
        } else {
            ids("\\n<teammate-message teammate_id=\\\"", "\\\"")
        }
    } else if prompt.starts_with("\"<task-notification>") {
        ids("\\n<task-id>", "</task-id>").map(|v| v[..1].to_vec())
    } else {
        None
    };
    tasks.map_or(Began::Person, Began::Tasks)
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

        fn stop(&mut self, looked: bool) {
            self.hook(Verb::SubReconcile, r#"{"hook_event_name":"Stop"}"#, looked);
            self.0.insert("@panestate".into(), "done".into());
        }

        fn unseen(&self) -> bool {
            !self.get(UNSEEN).is_empty()
        }
    }

    const PEER: &str = "Another Claude session sent a message:\n<cross-session-message from=\"uds:/x.sock\" from-name=\"Lead\">\nGo on.\n</cross-session-message>";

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
                "/loop 5m look".into(),
                "next".into(),
            ];
            for t in &not_sure {
                assert!(after(t), "{first}: {t}");
            }
            assert!(!after(PEER), "{first}");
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
