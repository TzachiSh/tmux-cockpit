//! The dispatcher (#2112, #2119): one event through each plugin that holds a grant for it, in
//! the compiled order of [`super::plugins::ALL`]. A plugin's writes beyond its grant are dropped,
//! and so is all of a plugin whose `on` fails or panics. Each drop, failure and panic is one
//! fault, and the plugins after it still run. `on` runs through [`crate::panics::in_plugin`], so
//! its panic is caught, and a panic anywhere else still ends the process by SIGABRT. [`sub`] is a
//! `sub-*` verb's work around it, which writes the trace line `@cockpit_trace` asks for
//! ([`super::trace`]).
use super::env::Env;
use super::event::HookEvent;
use super::plan::{Dir, Op};
use super::plugin::{Ctx, Grant, Plugin};
use super::trace::{self, Call, Mode};
use std::time::Instant;

/// What one event's dispatch made: the writes the plugins returned within their grants, in plugin
/// order, and one record for each plugin that ran, in the order it ran.
#[derive(Default)]
pub struct Run {
    pub ops: Vec<Op>,
    pub ran: Vec<Ran>,
}

/// One plugin that ran ([`run`]): its name, the microseconds its `on` took, the folders of the
/// writes its grant kept and of those it planned beyond its grant ([`folders`]), and its fault
/// when its `on` failed or panicked. A record never holds both a drop and a fault, as only an `on`
/// that returns its writes can plan one beyond its grant.
#[derive(Debug, PartialEq)]
pub struct Ran {
    pub name: &'static str,
    pub us: u64,
    pub kept: Vec<Dir>,
    pub dropped: Vec<Dir>,
    pub fault: Option<Fault>,
}

/// How a plugin's `on` failed ([`crate::panics::in_plugin`]).
#[derive(Debug, PartialEq)]
pub enum Fault {
    /// The error `on` returned.
    Error(String),
    /// A caught panic, with its place, `file:line:col`, or none for an unwind that ran no hook.
    Panic(Option<String>),
}

/// `ev` through each of `plugins` that holds a grant for it, in their order.
fn run(ev: &HookEvent, cx: &Ctx, plugins: &[&dyn Plugin]) -> Run {
    let mut run = Run::default();
    for p in plugins {
        let Some(g) = grant(*p, ev) else { continue };
        let clock = Instant::now();
        let done = crate::panics::in_plugin(|| p.on(ev, cx));
        let us = trace::micros(clock.elapsed());
        let (kept, dropped, fault) = match done {
            Ok(Ok(fx)) => {
                let (kept, beyond): (Vec<Op>, Vec<Op>) = fx.files.into_iter().partition(|op| g.holds(op));
                let kept_in = folders(&kept);
                run.ops.extend(kept);
                (kept_in, folders(&beyond), None)
            }
            Ok(Err(why)) => (Vec::new(), Vec::new(), Some(Fault::Error(why))),
            Err(at) => (Vec::new(), Vec::new(), Some(Fault::Panic(at))),
        };
        run.ran.push(Ran {
            name: p.name(),
            us,
            kept,
            dropped,
            fault,
        });
    }
    run
}

/// The folders `ops` write in, each once, in [`Dir::ALL`]'s order.
fn folders(ops: &[Op]) -> Vec<Dir> {
    Dir::ALL.into_iter().filter(|d| ops.iter().any(|op| op.dir() == *d)).collect()
}

/// The plugin's grant for `ev`: the first whose event is the payload's and whose matcher, if it
/// has one, is the tool's name.
fn grant(p: &dyn Plugin, ev: &HookEvent) -> Option<&'static Grant> {
    let (event, tool) = (ev.body.event(), ev.tool());
    p.grants()
        .iter()
        .find(|g| g.event == event && g.matcher.is_none_or(|m| tool == Some(m)))
}

/// How the call ends: done, or failed with each drop and fault the records hold on one line, in
/// the plugins' order, which hook_run shows on each call in tmux. A drop names its folders in
/// name order.
fn said(ran: &[Ran]) -> Result<(), String> {
    let mut lines = Vec::new();
    for r in ran {
        if !r.dropped.is_empty() {
            let mut dirs: Vec<&str> = r.dropped.iter().map(|d| d.name()).collect();
            dirs.sort_unstable();
            let dirs = dirs.iter().map(|d| format!("{d}/")).collect::<Vec<_>>().join(", ");
            lines.push(format!("plugin {} wrote beyond its grant in {dirs}, dropped", r.name));
        }
        match &r.fault {
            Some(Fault::Error(why)) => lines.push(format!("plugin {} failed: {why}", r.name)),
            Some(Fault::Panic(Some(at))) => lines.push(format!("plugin {} panicked at {at}", r.name)),
            Some(Fault::Panic(None)) => lines.push(format!("plugin {} panicked with no location", r.name)),
            None => {}
        }
    }
    if lines.is_empty() { Ok(()) } else { Err(lines.join("; ")) }
}

/// A `sub-*` verb's work once its payload types. In a tmux pane ([`Env::in_pane`]) it first reads
/// the trace's mode once with `read` ([`trace::mode`], a function for the test), and out of one
/// the mode is `errors` with no read. Then `ev` goes through `plugins` ([`run`]), and the writes
/// their grants allow and, after them, the trace line the mode asks for ([`trace::op`]) are made
/// in the hook's folders ([`super::files`]), and at SessionEnd the trace's sweep, in every mode
/// ([`trace::sweep`]). Every fault is then the verb's one error ([`said`]),
/// which ends it in exit 1 after those writes. A read that fails, or names no mode, is the verb's
/// error before any plugin runs, and nothing is written (ruling 7 on #2119). With no state folder
/// nothing is read. `start` is when the call began, before its payload read, and `cut` is whether
/// that read stopped at its bound.
pub fn sub(
    env: &Env,
    ev: &HookEvent,
    plugins: &[&dyn Plugin],
    start: Instant,
    cut: bool,
    read: impl FnOnce() -> Result<Mode, String>,
) -> Result<(), String> {
    let mut ran: Vec<Ran> = Vec::new();
    super::files(env, |_, now| {
        let (mode, tmux_calls) = if env.in_pane() { (read()?, 1) } else { (Mode::Errors, 0) };
        let mut r = run(ev, &Ctx { now }, plugins);
        let call = Call {
            ev,
            pane: env.pane(),
            now,
            cut,
            us: trace::micros(start.elapsed()),
            tmux_calls,
        };
        r.ops.extend(trace::op(&call, &r.ran, mode));
        r.ops.extend(trace::sweep(ev, now));
        ran = r.ran;
        Ok(r.ops)
    })?;
    said(&ran)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hook::Verb;
    use crate::hook::apply::tests::{aged, fixture, own};
    use crate::hook::event::{Event, read};
    use crate::hook::plugin::{Cap, Effects, Scope};
    use crate::hook::trace::tests::SESSION;
    use serde_json::{Value, json};
    use std::os::unix::process::ExitStatusExt;
    use std::panic::Location;
    use std::path::Path;
    use std::sync::OnceLock;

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

    /// `verb`'s payload through `plugins`: the writes kept, and the records with each `on`'s time
    /// set to 0.
    fn ops(verb: Verb, payload: &str, plugins: &[&dyn Plugin]) -> (Vec<Op>, Vec<Ran>) {
        let ev = read(verb, payload.as_bytes()).expect("the payload types");
        let r = run(&ev, &Ctx { now: 1_793_700_000 }, plugins);
        (r.ops, r.ran.into_iter().map(|r| Ran { us: 0, ..r }).collect())
    }

    /// The record of a plugin that ran with no drop and no fault, and kept writes in `kept`.
    fn clean(name: &'static str, kept: &[Dir]) -> Ran {
        Ran {
            name,
            us: 0,
            kept: kept.to_vec(),
            dropped: vec![],
            fault: None,
        }
    }

    /// The mode read of a call out of a tmux pane, which makes none.
    fn unread() -> Result<Mode, String> {
        unreachable!("a call out of a tmux pane reads no mode")
    }

    /// `plugins` through [`sub`] on a SubagentStart of the session [`SESSION`], a UUID, with the
    /// state folder `dir`, out of a tmux pane.
    fn subbed(dir: &Path, plugins: &[&dyn Plugin]) -> Result<(), String> {
        let p = format!(r#"{{"session_id":"{SESSION}"}}"#);
        let ev = read(Verb::SubStart, p.as_bytes()).expect("the payload types");
        let env = Env::state_home(dir.to_str().expect("a utf-8 temp dir"));
        sub(&env, &ev, plugins, Instant::now(), false, unread)
    }

    /// [`subbed`] in the tmux pane %5, with the trace's mode `mode` gives.
    fn paned(dir: &Path, plugins: &[&dyn Plugin], mode: impl FnOnce() -> Result<Mode, String>) -> Result<(), String> {
        let p = format!(r#"{{"session_id":"{SESSION}"}}"#);
        let ev = read(Verb::SubStart, p.as_bytes()).expect("the payload types");
        let env = Env::in_pane_of(dir.to_str().expect("a utf-8 temp dir"), "%5");
        sub(&env, &ev, plugins, Instant::now(), false, mode)
    }

    /// The one trace line of [`SESSION`] in `root`, the state folder's `tmux-cockpit/`.
    fn line_in(root: &Path) -> Value {
        let text = std::fs::read_to_string(root.join(format!("trace/{SESSION}.jsonl"))).expect("a trace file");
        assert_eq!(text.lines().count(), 1, "{text}");
        serde_json::from_str(&text).expect("the line is JSON")
    }

    /// [`line_in`] with its second and its times set to 0.
    fn traced(root: &Path) -> Value {
        let mut line = line_in(root);
        line["at"] = json!(0);
        line["us"] = json!(0);
        for e in line["plugins"].as_array_mut().expect("the plugins") {
            e["us"] = json!(0);
        }
        line
    }

    const S1: &str = r#"{"session_id":"s1"}"#;

    #[test]
    fn a_plugin_runs_only_on_an_event_it_holds_a_grant_for() {
        let p = P("start", START, a);
        assert_eq!(
            ops(Verb::SubStart, S1, &[&p]),
            (vec![op(Dir::Subs, "a")], vec![clean("start", &[Dir::Subs])])
        );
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
        let (got, ran) = ops(Verb::SubStart, S1, &[&P("rogue", START, rogue)]);
        assert_eq!(got, vec![op(Dir::Subs, "a")]);
        let record = Ran {
            name: "rogue",
            us: 0,
            kept: vec![Dir::Subs],
            dropped: vec![Dir::Accounts],
            fault: None,
        };
        assert_eq!(ran, vec![record]);
        assert_eq!(said(&ran), Err(fault));
    }

    #[test]
    fn a_plugins_error_drops_its_effects_and_the_others_still_apply() {
        let (fails, next) = (P("fails", START, || Err("no answer".into())), P("next", START, a));
        let fault = "plugin fails failed: no answer".to_string();
        let (got, ran) = ops(Verb::SubStart, S1, &[&fails, &next]);
        assert_eq!(got, vec![op(Dir::Subs, "a")]);
        let failed = Ran {
            name: "fails",
            us: 0,
            kept: vec![],
            dropped: vec![],
            fault: Some(Fault::Error("no answer".into())),
        };
        assert_eq!(ran, vec![failed, clean("next", &[Dir::Subs])]);
        assert_eq!(said(&ran), Err(fault));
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
        let (got, ran) = ops(Verb::SubEnd, S1, crate::hook::plugins::ALL);
        assert_eq!(ran, vec![clean("subagent-log", &[Dir::Subs, Dir::Writes])]);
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
            (vec![kill], vec![clean("subagent-log", &[Dir::Subs])])
        );
        assert_eq!(ops(Verb::SubTaskstop, &stop("Bash"), crate::hook::plugins::ALL), (vec![], vec![]));
    }

    /// #2119: a write beyond a plugin's grant fails the verb after the writes its grant allows.
    /// The subs/ row is on disk, accounts/ gets nothing, and the fault is the verb's error, which
    /// hook_run shows on exit 1.
    #[test]
    fn a_fault_fails_the_verb_after_the_writes_its_grant_allows() {
        let f = fixture("dispatch-fault");
        let env = Env::state_home(f.0.to_str().expect("a utf-8 temp dir"));
        let ev = read(Verb::SubStart, S1.as_bytes()).expect("the payload types");
        let fault = "plugin rogue wrote beyond its grant in accounts/, dropped".to_string();
        assert_eq!(
            sub(&env, &ev, &[&P("rogue", START, spills)], Instant::now(), false, unread),
            Err(fault)
        );
        let root = f.0.join("tmux-cockpit");
        assert_eq!(std::fs::read_to_string(root.join("subs/s1.log")).ok().as_deref(), Some("a\n"));
        assert!(!root.join("accounts").exists());
    }

    fn spills() -> Result<Effects, String> {
        fx(vec![op(Dir::Subs, "a\n"), op(Dir::Accounts, "x\n")])
    }

    /// #2119: a call with a fault leaves one trace line in `trace/<session_id>.jsonl`, beside the
    /// writes the grants allow: an entry for each plugin that ran, in order, with the folders of
    /// its kept and dropped writes. The verb still fails with the fault.
    #[test]
    fn a_plugins_fault_leaves_one_trace_line_after_the_others_write() {
        let f = fixture("dispatch-trace");
        let fault = "plugin rogue wrote beyond its grant in accounts/, dropped".to_string();
        assert_eq!(subbed(&f.0, &[&P("rogue", START, spills), &P("next", START, b)]), Err(fault));
        let root = f.0.join("tmux-cockpit");
        assert_eq!(std::fs::read_to_string(root.join("subs/s1.log")).ok().as_deref(), Some("a\nb"));
        let want = json!({
            "schema_version": 1, "at": 0, "session": SESSION.replace('-', ""), "event": "SubagentStart",
            "cut": false, "us": 0, "tmux_calls": 0,
            "plugins": [
                {"name": "rogue", "us": 0, "effects": ["subs"], "dropped": ["accounts"]},
                {"name": "next", "us": 0, "effects": ["subs"], "dropped": []}
            ]
        });
        assert_eq!(traced(&root), want);
    }

    /// #2119: a call with no fault and no drop leaves no trace line, and no `trace/` folder.
    #[test]
    fn a_clean_call_leaves_no_line() {
        let f = fixture("dispatch-clean");
        assert_eq!(subbed(&f.0, &[&P("next", START, a)]), Ok(()));
        let root = f.0.join("tmux-cockpit");
        assert_eq!(std::fs::read_to_string(root.join("subs/s1.log")).ok().as_deref(), Some("a"));
        assert!(!root.join("trace").exists());
    }

    /// #2119: the trace line is a write like the others, so a `trace/` that is a link gets no line
    /// (#1921), and the `subs/` row is still written.
    #[test]
    fn a_trace_folder_that_is_a_link_gets_no_line_and_subs_is_still_written() {
        use std::os::unix::fs::PermissionsExt;
        let f = fixture("dispatch-trace-link");
        let (root, held) = (f.0.join("tmux-cockpit"), f.0.join("held"));
        for d in [&root, &held] {
            std::fs::create_dir_all(d).unwrap();
            std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        std::os::unix::fs::symlink(&held, root.join("trace")).unwrap();
        let fault = "plugin rogue wrote beyond its grant in accounts/, dropped".to_string();
        assert_eq!(subbed(&f.0, &[&P("rogue", START, spills)]), Err(fault));
        assert_eq!(std::fs::read_to_string(root.join("subs/s1.log")).ok().as_deref(), Some("a\n"));
        assert_eq!(std::fs::read_dir(&held).unwrap().count(), 0);
    }

    /// #2119: a plugin that plans writes beyond its grant in two folders. Its record and its trace
    /// line keep them in [`Dir::ALL`]'s order, and the verb's error names them in name order.
    #[test]
    fn a_drop_in_two_folders_is_named_in_name_order_and_traced_in_folder_order() {
        fn two() -> Result<Effects, String> {
            fx(vec![op(Dir::Accounts, "x\n"), op(Dir::Writes, "y\n"), op(Dir::Subs, "a\n")])
        }
        let ran = ops(Verb::SubStart, S1, &[&P("two", START, two)]).1;
        let record = Ran {
            dropped: vec![Dir::Writes, Dir::Accounts],
            ..clean("two", &[Dir::Subs])
        };
        assert_eq!(ran, vec![record]);
        let fault = "plugin two wrote beyond its grant in accounts/, writes/, dropped".to_string();
        assert_eq!(said(&ran), Err(fault.clone()));
        let f = fixture("dispatch-two");
        assert_eq!(subbed(&f.0, &[&P("two", START, two)]), Err(fault));
        let line = traced(&f.0.join("tmux-cockpit"));
        assert_eq!(line["plugins"][0]["dropped"], json!(["writes", "accounts"]));
    }

    /// #2119: a line's times are measured. A plugin whose `on` takes 2 ms has an entry of at least
    /// 2000 microseconds, and the call, which holds that `on`, takes as long. Lower bounds alone, so
    /// load cannot fail the row.
    #[test]
    fn a_line_times_each_plugins_on_and_the_call() {
        let naps = P("naps", START, || {
            std::thread::sleep(std::time::Duration::from_millis(2));
            Err("no answer".into())
        });
        let f = fixture("dispatch-us");
        assert_eq!(subbed(&f.0, &[&naps]), Err("plugin naps failed: no answer".to_string()));
        let line = line_in(&f.0.join("tmux-cockpit"));
        let us = |v: &Value| v.as_u64().expect("a time in microseconds");
        assert!(us(&line["plugins"][0]["us"]) >= 2000, "the plugin's on: {line}");
        assert!(us(&line["us"]) >= 2000, "the call: {line}");
    }

    /// #2119: in a tmux pane the mode decides. `off` writes no line for a call with a fault, which
    /// still fails the verb after its writes, and `on` writes one for a clean call, which names the
    /// pane and the one tmux call that read the mode.
    #[test]
    fn in_a_pane_off_writes_no_line_for_a_fault_and_on_one_for_a_clean_call() {
        let f = fixture("dispatch-off");
        let fault = "plugin rogue wrote beyond its grant in accounts/, dropped".to_string();
        assert_eq!(paned(&f.0, &[&P("rogue", START, spills)], || Ok(Mode::Off)), Err(fault));
        let root = f.0.join("tmux-cockpit");
        assert_eq!(std::fs::read_to_string(root.join("subs/s1.log")).ok().as_deref(), Some("a\n"));
        assert!(!root.join("trace").exists());
        let f = fixture("dispatch-on");
        assert_eq!(paned(&f.0, &[&P("next", START, a)], || Ok(Mode::On)), Ok(()));
        let line = traced(&f.0.join("tmux-cockpit"));
        let names = (&line["pane"], &line["tmux_calls"], &line["plugins"][0]["name"]);
        assert_eq!(names, (&json!("%5"), &json!(1), &json!("next")), "{line}");
    }

    /// #2119, ruling 7: a read of the mode that fails runs no plugin and writes nothing, and its
    /// words are the verb's error.
    #[test]
    fn a_failed_read_of_the_mode_runs_no_plugin_and_writes_nothing() {
        let f = fixture("dispatch-unread");
        let why = "tmux gave no @cockpit_trace: no server running on /zz".to_string();
        assert_eq!(paned(&f.0, &[&P("next", START, a)], || Err(why.clone())), Err(why));
        assert!(!f.0.join("tmux-cockpit").exists());
    }

    /// #2119: a call with no state folder writes nothing, so it reads no mode, in a pane too.
    #[test]
    fn a_call_with_no_state_folder_reads_no_mode() {
        let p = format!(r#"{{"session_id":"{SESSION}"}}"#);
        let ev = read(Verb::SubStart, p.as_bytes()).expect("the payload types");
        let env = Env::in_pane_of("rel", "%5");
        assert_eq!(sub(&env, &ev, &[&P("next", START, a)], Instant::now(), false, unread), Ok(()));
    }

    /// #2119: SessionEnd sweeps the trace files nobody wrote for 7 days, with `off` and no plugin
    /// too, as the sweep is the dispatcher's. Another event sweeps nothing.
    #[test]
    fn session_end_sweeps_trace_files_nobody_wrote_for_7_days() {
        let f = fixture("dispatch-sweep");
        let trace = f.0.join("tmux-cockpit/trace");
        own(&trace);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("a clock after 1970")
            .as_secs();
        for (name, days) in [("old.jsonl", 8), ("old.jsonl.1", 8), ("recent.jsonl", 6)] {
            aged(&trace.join(name), now, days);
        }
        let left = || {
            let mut v: Vec<String> = std::fs::read_dir(&trace)
                .expect("trace/")
                .map(|e| e.expect("an entry").file_name().to_string_lossy().into_owned())
                .collect();
            v.sort();
            v
        };
        assert_eq!(paned(&f.0, &[&P("next", START, a)], || Ok(Mode::On)), Ok(()));
        let mut want = vec![
            "old.jsonl".to_string(),
            "old.jsonl.1".into(),
            "recent.jsonl".into(),
            format!("{SESSION}.jsonl"),
        ];
        want.sort();
        assert_eq!(left(), want, "a SubagentStart sweeps nothing");
        let p = format!(r#"{{"session_id":"{SESSION}"}}"#);
        let end = read(Verb::SubEnd, p.as_bytes()).expect("the payload types");
        let env = Env::in_pane_of(f.0.to_str().expect("a utf-8 temp dir"), "%5");
        assert_eq!(sub(&env, &end, &[], Instant::now(), false, || Ok(Mode::Off)), Ok(()));
        want.retain(|n| !n.starts_with("old."));
        assert_eq!(left(), want);
    }

    /// Where `boom` panicked, kept by `panic_here` first, so a row compares the whole fault line.
    static BOOM_AT: OnceLock<&'static Location<'static>> = OnceLock::new();

    /// Panics at its caller's call, which it keeps in `BOOM_AT` first: under `#[track_caller]` the
    /// panic and `Location::caller` both name that call.
    #[track_caller]
    fn panic_here() -> ! {
        let _ = BOOM_AT.set(Location::caller());
        panic!("zz boom");
    }

    fn boom() -> Result<Effects, String> {
        panic_here()
    }

    fn resumes() -> Result<Effects, String> {
        std::panic::resume_unwind(Box::new("zz resumed"))
    }

    fn spawns() -> Result<Effects, String> {
        let _ = std::thread::spawn(worker).join();
        fx(vec![])
    }

    fn worker() {
        panic!("zz thread");
    }

    const CHILD: &str = "hook::dispatch::tests::child";

    /// The child half of the rows below, run by `crate::panics::tests::run`. With `PANICS_CHILD`
    /// unset it returns, so a plain run passes it. Each mode installs the hook first, as main does.
    /// `caught:<dir>` runs `boom`, `resumes` and then `next` through [`sub`] with the state folder
    /// `dir`, which the row made and removes, and checks both faults. `after` runs `boom`, then
    /// panics on its own thread. `thread` runs `boom`, then `spawns`, whose thread panics. Any
    /// other mode fails before the hook is in.
    #[test]
    fn child() {
        let Ok(how) = std::env::var("PANICS_CHILD") else {
            return;
        };
        let (mode, dir) = how.split_once(':').unwrap_or((how.as_str(), ""));
        assert!(["caught", "after", "thread"].contains(&mode), "no child mode {how:?}");
        crate::panics::install();
        let (boom, next) = (P("boom", START, boom), P("next", START, a));
        if mode == "caught" {
            let ev = read(Verb::SubStart, S1.as_bytes()).expect("the payload types");
            let resumes = P("resumes", START, resumes);
            let done = sub(&Env::state_home(dir), &ev, &[&boom, &resumes, &next], Instant::now(), false, unread);
            let at = BOOM_AT.get().expect("boom ran");
            let want = format!("plugin boom panicked at {at}; plugin resumes panicked with no location");
            assert_eq!(done, Err(want));
        } else if mode == "after" {
            let ran = ops(Verb::SubStart, S1, &[&boom]).1;
            let caught = ran.len() == 1 && matches!(ran[0].fault, Some(Fault::Panic(_)));
            assert!(caught, "boom was not caught");
            panic!("zz after");
        } else {
            ops(Verb::SubStart, S1, &[&boom, &P("spawns", START, spawns)]);
        }
    }

    /// #2119: a plugin's panic is caught and fails the verb after the writes the others keep. The
    /// child checks the whole error: boom's fault, with the panic's file, line and column, then
    /// the fault of `resumes`, which runs no hook, so it has no place, not one left from boom. And
    /// `next`'s row is on disk. The hook returns before std's message, so stderr stays empty.
    #[test]
    fn a_plugins_panic_fails_the_verb_after_the_writes_the_others_keep() {
        let f = fixture("dispatch-panic");
        let how = format!("caught:{}", f.0.to_str().expect("a utf-8 temp dir"));
        let (status, _, err) = crate::panics::tests::run(CHILD, &how);
        assert_eq!(status.code(), Some(0), "{status:?} {err}");
        assert!(err.is_empty(), "{err}");
        let log = std::fs::read_to_string(f.0.join("tmux-cockpit/subs/s1.log"));
        assert_eq!(log.ok().as_deref(), Some("a"));
    }

    /// #2119: once a plugin's panic is caught, a panic outside any plugin still ends the process by
    /// SIGABRT after its message.
    #[test]
    fn a_panic_after_a_caught_one_still_aborts() {
        let (status, _, err) = crate::panics::tests::run(CHILD, "after");
        assert_eq!(status.signal(), Some(libc::SIGABRT), "{status:?} {err}");
        assert!(err.contains("zz after") && !err.contains("zz boom"), "{err}");
    }

    /// #2119: the flag is per thread, so a panic on a thread a plugin spawns ends the process by
    /// SIGABRT, as any panic outside a plugin does.
    #[test]
    fn a_panic_on_a_thread_a_plugin_spawns_aborts() {
        let (status, _, err) = crate::panics::tests::run(CHILD, "thread");
        assert_eq!(status.signal(), Some(libc::SIGABRT), "{status:?} {err}");
        assert!(err.contains("zz thread") && !err.contains("zz boom"), "{err}");
    }

    /// #2119: `resume_unwind` unwinds with no hook, so the panic has no place: the fault says so,
    /// and the next plugin's write is kept. No hook runs, so this needs no child.
    #[test]
    fn a_panic_with_no_location_says_so_and_the_next_plugin_still_applies() {
        let resumes = P("resumes", START, resumes);
        let fault = "plugin resumes panicked with no location".to_string();
        let (got, ran) = ops(Verb::SubStart, S1, &[&resumes, &P("next", START, a)]);
        assert_eq!(got, vec![op(Dir::Subs, "a")]);
        let resumed = Ran {
            name: "resumes",
            us: 0,
            kept: vec![],
            dropped: vec![],
            fault: Some(Fault::Panic(None)),
        };
        assert_eq!(ran, vec![resumed, clean("next", &[Dir::Subs])]);
        assert_eq!(said(&ran), Err(fault));
    }
}
