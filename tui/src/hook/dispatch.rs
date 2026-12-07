//! The dispatcher (#2112, #2119): one event through each plugin that holds a grant for it, in
//! the compiled order of [`super::plugins::ALL`]. A plugin's writes beyond its grant are dropped,
//! and so is all of a plugin whose `on` fails or panics. Each drop, failure and panic is one
//! fault, and the plugins after it still run. `on` runs through [`crate::panics::in_plugin`], so
//! its panic is caught, and a panic anywhere else still ends the process by SIGABRT. [`sub`] is a
//! `sub-*` verb's work around it.
use super::env::Env;
use super::event::HookEvent;
use super::plan::{Dir, Op};
use super::plugin::{Ctx, Grant, Plugin};

/// What one event's dispatch made: the writes the plugins returned within their grants, in plugin
/// order, and one record for each plugin that ran, in the order it ran.
#[derive(Default)]
pub struct Run {
    pub ops: Vec<Op>,
    pub ran: Vec<Ran>,
}

/// One plugin that ran ([`run`]): its name, the folders it planned writes in beyond its grant,
/// each once in [`Dir::ALL`]'s order, and its fault when its `on` failed or panicked. A record
/// never holds both a drop and a fault, as only an `on` that returns its writes can plan one
/// beyond its grant.
#[derive(Debug, PartialEq)]
pub struct Ran {
    pub name: &'static str,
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
        let (dropped, fault) = match crate::panics::in_plugin(|| p.on(ev, cx)) {
            Ok(Ok(fx)) => {
                let (kept, beyond): (Vec<Op>, Vec<Op>) = fx.files.into_iter().partition(|op| g.holds(op));
                run.ops.extend(kept);
                let dropped: Vec<Dir> = Dir::ALL.into_iter().filter(|d| beyond.iter().any(|op| op.dir() == *d)).collect();
                (dropped, None)
            }
            Ok(Err(why)) => (Vec::new(), Some(Fault::Error(why))),
            Err(at) => (Vec::new(), Some(Fault::Panic(at))),
        };
        run.ran.push(Ran {
            name: p.name(),
            dropped,
            fault,
        });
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

/// A `sub-*` verb's work once its payload types: `ev` through `plugins` ([`run`]), the writes their
/// grants allow made in the hook's folders ([`super::files`]), then every fault as the verb's one
/// error ([`said`]), which ends it in exit 1 after those writes.
pub fn sub(env: &Env, ev: &HookEvent, plugins: &[&dyn Plugin]) -> Result<(), String> {
    let mut ran: Vec<Ran> = Vec::new();
    super::files(env, |_, now| {
        let r = run(ev, &Ctx { now }, plugins);
        ran = r.ran;
        r.ops
    });
    said(&ran)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hook::Verb;
    use crate::hook::apply::tests::fixture;
    use crate::hook::event::{Event, read};
    use crate::hook::plan::Dir;
    use crate::hook::plugin::{Cap, Effects, Scope};
    use std::os::unix::process::ExitStatusExt;
    use std::panic::Location;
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

    fn ops(verb: Verb, payload: &str, plugins: &[&dyn Plugin]) -> (Vec<Op>, Vec<Ran>) {
        let ev = read(verb, payload.as_bytes()).expect("the payload types");
        let r = run(&ev, &Ctx { now: 1_793_700_000 }, plugins);
        (r.ops, r.ran)
    }

    /// The record of a plugin that ran with no drop and no fault.
    fn clean(name: &'static str) -> Ran {
        Ran {
            name,
            dropped: vec![],
            fault: None,
        }
    }

    const S1: &str = r#"{"session_id":"s1"}"#;

    #[test]
    fn a_plugin_runs_only_on_an_event_it_holds_a_grant_for() {
        let p = P("start", START, a);
        assert_eq!(ops(Verb::SubStart, S1, &[&p]), (vec![op(Dir::Subs, "a")], vec![clean("start")]));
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
            dropped: vec![],
            fault: Some(Fault::Error("no answer".into())),
        };
        assert_eq!(ran, vec![failed, clean("next")]);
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
        assert_eq!(ran, vec![clean("subagent-log")]);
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
            (vec![kill], vec![clean("subagent-log")])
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
            let done = sub(&Env::state_home(dir), &ev, &[&boom, &resumes, &next]);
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
            dropped: vec![],
            fault: Some(Fault::Panic(None)),
        };
        assert_eq!(ran, vec![resumed, clean("next")]);
        assert_eq!(said(&ran), Err(fault));
    }
}
