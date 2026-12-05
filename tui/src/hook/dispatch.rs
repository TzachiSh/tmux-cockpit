//! The dispatcher (#2112, #2119): one event through each plugin that holds a grant for it, in
//! the compiled order of [`super::plugins::ALL`]. A plugin's writes beyond its grant are dropped,
//! and so is all of a plugin whose `on` fails. Each drop and each failure is one fault, and the
//! plugins after it still run. `on` is called plainly, so a plugin's panic still ends the
//! process by SIGABRT ([`crate::panics`]). [`sub`] is a `sub-*` verb's work around it.
use super::env::Env;
use super::event::HookEvent;
use super::plan::Op;
use super::plugin::{Ctx, Grant, Plugin};

/// What one event's dispatch made: the writes the plugins returned within their grants, in plugin
/// order, and one line for each plugin's fault.
#[derive(Default)]
pub struct Run {
    pub ops: Vec<Op>,
    pub faults: Vec<String>,
}

/// `ev` through each of `plugins` that holds a grant for it, in their order.
fn run(ev: &HookEvent, cx: &Ctx, plugins: &[&dyn Plugin]) -> Run {
    let mut run = Run::default();
    for p in plugins {
        let Some(g) = grant(*p, ev) else { continue };
        match p.on(ev, cx) {
            Ok(fx) => {
                let (kept, beyond): (Vec<Op>, Vec<Op>) = fx.files.into_iter().partition(|op| g.holds(op));
                run.ops.extend(kept);
                let mut dirs: Vec<&str> = beyond.iter().map(|op| op.dir().name()).collect();
                dirs.sort_unstable();
                dirs.dedup();
                if !dirs.is_empty() {
                    let dirs = dirs.iter().map(|d| format!("{d}/")).collect::<Vec<_>>().join(", ");
                    run.faults
                        .push(format!("plugin {} wrote beyond its grant in {dirs}, dropped", p.name()));
                }
            }
            Err(why) => run.faults.push(format!("plugin {} failed: {why}", p.name())),
        }
    }
    run
}

/// The plugin's grant for `ev`: the first whose event is the payload's and whose matcher, if it
/// has one, is the tool's name.
fn grant(p: &dyn Plugin, ev: &HookEvent) -> Option<&'static Grant> {
    let (event, tool) = (ev.body.event(), ev.tool());
    p.grants()
        .iter()
        .find(|g| g.event == event && g.matcher.is_none_or(|m| tool == Some(m)))
}

/// How the call ends: done, or failed with every fault on one line, which hook_run shows once.
fn said(faults: &[String]) -> Result<(), String> {
    if faults.is_empty() { Ok(()) } else { Err(faults.join("; ")) }
}

/// A `sub-*` verb's work once its payload types: `ev` through `plugins` ([`run`]), the writes their
/// grants allow made in the hook's folders ([`super::files`]), then every fault as the verb's one
/// error ([`said`]), which ends it in exit 1 after those writes.
pub fn sub(env: &Env, ev: &HookEvent, plugins: &[&dyn Plugin]) -> Result<(), String> {
    let mut faults: Vec<String> = Vec::new();
    super::files(env, |_, now| {
        let r = run(ev, &Ctx { now }, plugins);
        faults = r.faults;
        r.ops
    });
    said(&faults)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hook::Verb;
    use crate::hook::apply::tests::fixture;
    use crate::hook::event::{Event, read};
    use crate::hook::plan::Dir;
    use crate::hook::plugin::{Cap, Effects, Scope};

    /// A test plugin: its name, its grants, and what its `on` returns, whatever the event.
    struct P(&'static str, &'static [Grant], fn() -> Result<Effects, String>);

    impl Plugin for P {
        fn name(&self) -> &'static str {
            self.0
        }

        fn grants(&self) -> &'static [Grant] {
            self.1
        }

        fn on(&self, _: &HookEvent, _: &Ctx) -> Result<Effects, String> {
            (self.2)()
        }
    }

    /// A grant of subs/ on `event`, for the tool `matcher` names when it names one.
    const fn g(event: Event, matcher: Option<&'static str>) -> Grant {
        Grant {
            event,
            matcher,
            caps: &[Cap::State(Scope::Files(Dir::Subs))],
        }
    }

    static START: &[Grant] = &[g(Event::SubagentStart, None)];

    fn op(dir: Dir, line: &str) -> Op {
        Op::Append {
            dir,
            name: "s1.log".into(),
            line: line.into(),
        }
    }

    fn fx(files: Vec<Op>) -> Result<Effects, String> {
        Ok(Effects { files })
    }

    fn a() -> Result<Effects, String> {
        fx(vec![op(Dir::Subs, "a")])
    }

    fn b() -> Result<Effects, String> {
        fx(vec![op(Dir::Subs, "b")])
    }

    fn ops(verb: Verb, payload: &str, plugins: &[&dyn Plugin]) -> (Vec<Op>, Vec<String>) {
        let ev = read(verb, payload.as_bytes()).expect("the payload types");
        let r = run(&ev, &Ctx { now: 1_793_700_000 }, plugins);
        (r.ops, r.faults)
    }

    const S1: &str = r#"{"session_id":"s1"}"#;

    #[test]
    fn a_plugin_runs_only_on_an_event_it_holds_a_grant_for() {
        let p = P("start", START, a);
        assert_eq!(ops(Verb::SubStart, S1, &[&p]), (vec![op(Dir::Subs, "a")], vec![]));
        assert_eq!(ops(Verb::SubStop, S1, &[&p]), (vec![], vec![]));
    }

    #[test]
    fn a_matcher_names_the_tool_a_plugin_runs_for() {
        static G: &[Grant] = &[g(Event::PostToolUse, Some("TaskStop"))];
        let p = P("stop", G, a);
        let tool = |t: &str| format!(r#"{{"session_id":"s1","tool_name":"{t}"}}"#);
        assert_eq!(ops(Verb::SubTaskstop, &tool("TaskStop"), &[&p]).0, vec![op(Dir::Subs, "a")]);
        assert_eq!(ops(Verb::SubTaskstop, &tool("Bash"), &[&p]).0, vec![]);
        assert_eq!(ops(Verb::SubTaskstop, S1, &[&p]).0, vec![], "no tool");
    }

    #[test]
    fn an_effect_beyond_the_grant_is_dropped_and_named_once() {
        fn rogue() -> Result<Effects, String> {
            fx(vec![op(Dir::Accounts, "x"), op(Dir::Subs, "a"), op(Dir::Accounts, "y")])
        }
        let fault = "plugin rogue wrote beyond its grant in accounts/, dropped".to_string();
        assert_eq!(
            ops(Verb::SubStart, S1, &[&P("rogue", START, rogue)]),
            (vec![op(Dir::Subs, "a")], vec![fault])
        );
    }

    #[test]
    fn a_plugins_error_drops_its_effects_and_the_others_still_apply() {
        let (fails, next) = (P("fails", START, || Err("no answer".into())), P("next", START, a));
        let fault = "plugin fails failed: no answer".to_string();
        assert_eq!(ops(Verb::SubStart, S1, &[&fails, &next]), (vec![op(Dir::Subs, "a")], vec![fault]));
    }

    #[test]
    fn plugins_run_in_their_compiled_order() {
        let (first, second) = (P("a", START, a), P("b", START, b));
        let want = vec![op(Dir::Subs, "a"), op(Dir::Subs, "b")];
        assert_eq!(ops(Verb::SubStart, S1, &[&first, &second]).0, want);
    }

    /// Ruling 8 on #2119: SessionEnd's grant holds writes/ as well as subs/, so the session's list
    /// goes with its log, and no fault.
    #[test]
    fn subagent_log_drops_a_sessions_files_and_list_at_session_end() {
        let (got, faults) = ops(Verb::SubEnd, S1, crate::hook::plugins::ALL);
        assert_eq!(faults, Vec::<String>::new());
        let list = Op::Remove {
            dir: Dir::Writes,
            names: vec!["s1".into()],
        };
        assert!(got.contains(&list), "{got:?}");
    }

    /// subs::taskstop reads no tool name since #2119. The PostToolUse grant's matcher runs
    /// subagent-log for TaskStop alone, so another tool's payload of that shape writes nothing.
    #[test]
    fn subagent_log_writes_a_taskstops_row_and_nothing_for_another_tool() {
        let stop = |tool: &str| {
            format!(
                r#"{{"session_id":"s1","tool_name":"{tool}","tool_input":{{"task_id":"x"}},"tool_response":{{"task_id":"a1","task_type":"local_agent"}}}}"#
            )
        };
        let kill = Op::Append {
            dir: Dir::Subs,
            name: "s1.log".into(),
            line: "1793700000\tkill\ta1\n".into(),
        };
        assert_eq!(
            ops(Verb::SubTaskstop, &stop("TaskStop"), crate::hook::plugins::ALL),
            (vec![kill], vec![])
        );
        assert_eq!(ops(Verb::SubTaskstop, &stop("Bash"), crate::hook::plugins::ALL), (vec![], vec![]));
    }

    /// #2119: a write beyond a plugin's grant fails the verb after the writes its grant allows.
    /// The subs/ row is on disk, accounts/ gets nothing, and the fault is the verb's error, which
    /// hook_run shows on exit 1.
    #[test]
    fn a_fault_fails_the_verb_after_the_writes_its_grant_allows() {
        fn spills() -> Result<Effects, String> {
            fx(vec![op(Dir::Subs, "a\n"), op(Dir::Accounts, "x\n")])
        }
        let f = fixture("dispatch-fault");
        let env = Env::state_home(f.0.to_str().expect("a utf-8 temp dir"));
        let ev = read(Verb::SubStart, S1.as_bytes()).expect("the payload types");
        let fault = "plugin rogue wrote beyond its grant in accounts/, dropped".to_string();
        assert_eq!(sub(&env, &ev, &[&P("rogue", START, spills)]), Err(fault));
        let root = f.0.join("tmux-cockpit");
        assert_eq!(std::fs::read_to_string(root.join("subs/s1.log")).ok().as_deref(), Some("a\n"));
        assert!(!root.join("accounts").exists());
    }
}
