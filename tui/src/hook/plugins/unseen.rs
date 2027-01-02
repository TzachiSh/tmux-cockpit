//! unseen (#3482): the plugin that notes on a pane whether the person has an answer there that they have not looked at,
//! [`UNSEEN`], for the board to show once the agent lies finished for long. It runs beside pane-state and writes no state.
//!
//! A turn is the person's unless it is proven to be another agent's: that agent's message found the pane `done`, where nothing
//! that the person asked for still runs, and no word of theirs came since. [`ASKED`] holds `agent` from that message on.
//!
//! - UserPromptSubmit: such a message sets it, and a prompt that is not known to be from an agent, a helper or a command drops
//!   it ([`Began`]). The reports of helpers and commands leave it. The person's prompt takes the mark off.
//! - It goes too as the pane begins to wait for the person, before they can answer (`needs_call` in panestate.rs), and as a
//!   Stop hands their queued review over (review_gate.rs).
//! - Stop: the person's turn sets the mark to its second, unless they look at the pane ([`looks`]). An agent's turn leaves the
//!   mark as it is, as an older answer of the person's may be unseen. The board reads it only while the pane is done.
//! - SessionStart of a new conversation drops both. One that goes on, as after an account switch, keeps them.
//!
//! Opening the pane takes the mark off too (`@cockpit_seen_mark` in cockpit.tmux), and so does the board.
use crate::hook::event::{Began, Body, Event, HookEvent};
use crate::hook::plugin::{Cap, Ctx, Effects, Grant, Plugin, Scope};

/// The unix second at which the last turn of the person's ended, while they have not looked at the pane since.
pub const UNSEEN: &str = "@cockpit_unseen";
/// `agent` while the pane's work is another agent's, else unset.
const ASKED: &str = "@cockpit_asked";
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
    Grant { event: Event::Stop, matcher: None, caps: PANE },
];

const READ: &str = "#{pane_id}\u{1f}#{@panestate}\u{1f}#{@cockpit_asked}\u{1f}#{@cockpit_unseen}";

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
        let mut f = said.splitn(3, '\u{1f}');
        let mut next = || f.next().unwrap_or("");
        let had = Had {
            state: next(),
            agents: next() == "agent",
            unseen: !next().is_empty(),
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
}

/// The clause that makes the work of `pane` the person's, for words of theirs that no prompt's hook tells of.
pub(crate) fn persons(pane: &str) -> String {
    format!("set-option -pqu -t {pane} {ASKED}")
}

fn plan(pane: &str, ev: &Body, had: &Had, now: u64, looked: impl FnOnce() -> bool) -> Vec<Vec<String>> {
    let call = |words: &[&str]| words.iter().map(|w| w.to_string()).collect::<Vec<_>>();
    let set = |name: &str, v: &str| call(&["set-option", "-pq", "-t", pane, name, v]);
    let unset = |name: &str| call(&["set-option", "-pqu", "-t", pane, name]);
    match ev {
        Body::SessionStart(e) if matches!(e.source, Some("startup" | "clear")) => [UNSEEN, ASKED].map(unset).into(),
        Body::UserPromptSubmit(e) => {
            // another prompt's hook may write after this one's read: the message asks tmux again as it writes, and the
            // person's prompt drops the note whatever was read
            match e.began() {
                Began::Session | Began::Plugin(MOD) if had.state == "done" && !had.agents => {
                    let set = format!("set-option -pq -t {pane} {ASKED} agent");
                    vec![call(&["if-shell", "-F", "-t", pane, "#{==:#{@panestate},done}", &set])]
                }
                Began::Session | Began::Plugin(MOD) | Began::Helpers(_) | Began::Task(_) => Vec::new(),
                Began::NoFrame if had.unseen => [ASKED, UNSEEN].map(unset).into(),
                Began::NoFrame | Began::Unread | Began::Plugin(_) => vec![unset(ASKED)],
            }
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
            };
            for c in plan("%1", &ev.body, &had, 100, || looked) {
                match (c[1].as_str(), &c[4..]) {
                    ("-F", [_, set]) => drop(self.0.insert(ASKED.into(), set.rsplit(' ').next().unwrap().into())),
                    ("-pqu", [n]) => drop(self.0.remove(n)),
                    ("-pq", [n, v]) => drop(self.0.insert(n.clone(), v.clone())),
                    _ => panic!("{c:?}"),
                }
            }
        }

        fn prompt(&mut self, text: &str) {
            let p = serde_json::json!({"hook_event_name": "UserPromptSubmit", "prompt": text});
            self.hook(Verb::Session, &p.to_string(), false);
            self.0.insert("@panestate".into(), "running".into());
        }

        /// The turn ends in `state`, `behind` with something of it still at work.
        fn stop(&mut self, state: &str, looked: bool) {
            self.hook(Verb::SubReconcile, r#"{"hook_event_name":"Stop"}"#, looked);
            self.0.insert("@panestate".into(), state.into());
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

    /// Main flow: an answer the person has not looked at is marked, whatever began the turn, and only work that is
    /// proven to be another agent's is not.
    #[test]
    fn a_turn_counts_as_its_askers_and_an_unseen_answer_is_marked() {
        let reports = [ended("b1"), helper("a1"), mates(&["Ann"]), mates(&["Ann", "Bob"])];
        // what came first, how its turn ended, then one more prompt and a turn that nobody looks at
        let after = |first: &str, state: &str, then: &str| {
            let mut p = Pane::default();
            p.0.insert("@panestate".into(), "done".into());
            p.prompt(first);
            p.stop(state, true);
            p.prompt(then);
            p.stop("done", false);
            p.unseen()
        };
        for t in &reports {
            assert!(after("do it", "behind", t), "{t}");
            assert!(!after(PEER, "behind", t), "{t}");
        }
        for t in [PEER, WAITS] {
            assert!(!after("do it", "done", t) && !after(PEER, "behind", t), "{t}");
            // something the person asked for may still come, or the pane tells nothing
            for state in ["behind", "error", "needs-input", "running", ""] {
                assert!(after("do it", state, t), "{state}: {t}");
            }
        }
        for t in [
            "<task-notification>\n<status>completed</status>",
            "The other-mod plugin sent a message:\nlook",
            "/loop 5m look",
            "next",
        ] {
            assert!(after(PEER, "done", t), "{t}");
        }
        // looked at as it ended
        let mut p = Pane::default();
        p.prompt("do it");
        p.stop("done", true);
        assert!(!p.unseen());
        // the person's answer stays unseen under another agent's turn, until their next prompt
        p.prompt("do it");
        p.stop("done", false);
        p.prompt(PEER);
        p.stop("done", false);
        assert!(p.unseen());
        p.prompt("thanks");
        assert!(!p.unseen());
        // a message into the person's running turn, and their prompt into another agent's
        p.prompt(PEER);
        p.stop("done", false);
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
        p.stop("done", false);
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
