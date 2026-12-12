//! The dispatcher (#2112, #2119): one event through each plugin that holds a grant for it, in
//! the compiled order of [`super::plugins::ALL`], but a plugin its switch turns `off`. A plugin's
//! writes, pane writes and wake beyond its grant are dropped, all of an observed plugin's, and all
//! of a plugin whose `on` fails or panics. A title is kept from the first plugin whose grant holds
//! [`Cap::Context`], and any other is dropped (#2112). Each drop, failure and panic is one fault,
//! and the plugins after it still run. `on` runs through [`crate::panics::in_plugin`], so its panic is
//! caught, and a panic anywhere else still ends the process by SIGABRT. [`sub`] is the work of a
//! `sub-*` verb and of `session` around it, which reads `@cockpit_trace` and the switches in one
//! tmux call and writes the trace line the mode asks for ([`super::trace`]). A fault is that
//! line's alone, and the verb is still done (ruling 5 on #2119).
use super::env::Env;
use super::event::{Event, HookEvent};
use super::plan::{Dir, Op};
use super::plugin::{Cap, Ctx, Grant, Plugin, Scope, Switch};
use super::trace::{self, Call, Mode};
use std::io::Write;
use std::time::Instant;

/// What one event's dispatch made: the writes and the pane writes the plugins returned within
/// their grants, in plugin order, whether a grant kept a wake, the title a grant kept, and one
/// record for each plugin that holds a grant for the event, in plugin order, an `off` one too.
#[derive(Default)]
pub struct Run {
    pub ops: Vec<Op>,
    pub tmux: Vec<Vec<String>>,
    pub wake: bool,
    pub title: Option<String>,
    pub ran: Vec<Ran>,
}

/// One plugin's turn at an event ([`run`]): its name, the microseconds its `on` took, what its
/// grant kept and what it planned beyond its grant, folders, the pane, the wake and the title
/// ([`folders`]),
/// its fault when its `on` failed or panicked, and its switch. A record never holds both a drop and a fault,
/// as only an `on` that returns its writes can plan one beyond its grant. An `off` plugin's record
/// holds its name and switch alone, as it did not run.
#[derive(Debug, PartialEq)]
pub struct Ran {
    pub name: &'static str,
    pub us: u64,
    pub kept: Vec<Cap>,
    pub dropped: Vec<Cap>,
    pub fault: Option<Fault>,
    pub switch: Switch,
}

/// How a plugin's `on` failed ([`crate::panics::in_plugin`]).
#[derive(Debug, PartialEq)]
pub enum Fault {
    /// `on` returned an error, which carries no text (#2233).
    Error,
    /// A caught panic, with its place, `file:line:col`, or none for an unwind that ran no hook.
    Panic(Option<String>),
}

/// `ev` through each of `plugins` that holds a grant for it, in their order, each as its switch in
/// `switches` says. An `off` plugin does not run, and its record holds its name and switch alone.
/// An observed one runs under a grant of [`Cap::Observe`], which holds no write, so each write it
/// plans is dropped and named. Before the `on` of a plugin that names a pane read
/// ([`Plugin::reads`]), in a tmux pane, `said` answers it for that pane, and the answer goes in
/// the plugin's [`Ctx`].
fn run(ev: &HookEvent, cx: &Ctx, plugins: &[&dyn Plugin], switches: &[Switch], said: &mut dyn FnMut(&str, &str) -> Option<String>) -> Run {
    let mut run = Run::default();
    for (p, s) in plugins.iter().zip(switches) {
        let Some(granted) = grant(*p, ev) else { continue };
        let observed;
        let g = match s {
            Switch::Off => {
                run.ran.push(Ran {
                    name: p.name(),
                    us: 0,
                    kept: Vec::new(),
                    dropped: Vec::new(),
                    fault: None,
                    switch: Switch::Off,
                });
                continue;
            }
            Switch::On => granted,
            Switch::Observe => {
                observed = Grant {
                    caps: &[Cap::Observe],
                    ..*granted
                };
                &observed
            }
        };
        let clock = Instant::now();
        let answer = p.reads().zip(cx.pane).and_then(|(format, pane)| said(pane, format));
        let cx = Ctx {
            said: answer.as_deref(),
            ..*cx
        };
        let done = crate::panics::in_plugin(|| p.on(ev, &cx));
        let us = trace::micros(clock.elapsed());
        let (kept, dropped, fault) = match done {
            Ok(Ok(fx)) => {
                let (kept, beyond): (Vec<Op>, Vec<Op>) = fx.files.into_iter().partition(|op| g.holds(op));
                let sets = !fx.tmux.is_empty();
                let set = sets && g.sets();
                let woke = fx.wake && g.wakes();
                let titles = fx.title.is_some();
                let titled = titles && g.titles() && run.title.is_none();
                let kept_in = folders(&kept, set, woke, titled);
                run.ops.extend(kept);
                if set {
                    run.tmux.extend(fx.tmux);
                }
                run.wake |= woke;
                if titled {
                    run.title = fx.title;
                }
                (kept_in, folders(&beyond, sets && !set, fx.wake && !woke, titles && !titled), None)
            }
            Ok(Err(())) => (Vec::new(), Vec::new(), Some(Fault::Error)),
            Err(at) => (Vec::new(), Vec::new(), Some(Fault::Panic(at))),
        };
        run.ran.push(Ran {
            name: p.name(),
            us,
            kept,
            dropped,
            fault,
            switch: *s,
        });
    }
    run
}

/// The folders `ops` write in, each once, in [`Dir::ALL`]'s order, then the pane when `pane`,
/// then the board when `wake`, then the title when `title`.
fn folders(ops: &[Op], pane: bool, wake: bool, title: bool) -> Vec<Cap> {
    let dirs = Dir::ALL.into_iter().filter(|d| ops.iter().any(|op| op.dir() == *d));
    let rest = [
        pane.then_some(Cap::State(Scope::PaneOpts)),
        wake.then_some(Cap::State(Scope::Board)),
        title.then_some(Cap::Context),
    ];
    dirs.map(|d| Cap::State(Scope::Files(d)))
        .chain(rest.into_iter().flatten())
        .collect()
}

/// The plugin's grant for `ev`: the first whose event is the payload's and whose matcher, if it
/// has one, is the tool's name.
fn grant(p: &dyn Plugin, ev: &HookEvent) -> Option<&'static Grant> {
    let (event, tool) = (ev.body.event(), ev.tool());
    p.grants()
        .iter()
        .find(|g| g.event == event && g.matcher.is_none_or(|m| tool == Some(m)))
}

/// The work of a `sub-*` verb and of `session` once the payload types. In a tmux pane
/// ([`Env::in_pane`]) it first reads the trace's mode and each plugin's switch with `read`
/// ([`settings`]), and out of one the mode is `errors` and every switch `on`, with no read. Then
/// `ev` goes through `plugins` ([`run`]), each pane read one tmux call
/// ([`crate::data::tmux`]). The writes their grants allow and, after them, the trace line the
/// mode asks for ([`trace::op`]) are made in the hook's folders ([`super::apply`]), and at
/// SessionEnd the trace's sweep, in every mode ([`trace::sweep`]). Then the pane writes are made,
/// one tmux call each ([`crate::data::tmux_set`]), and one tmux refuses is dropped: the next hook
/// writes again. A plugin's fault is in the trace line alone, and the verb is done (ruling 5 on
/// #2119): with `off`, or a line that cannot be written, the fault leaves no sign. A read that
/// fails, or names no mode or no switch, is the verb's error before any plugin runs, and nothing is
/// written (ruling 7 on #2119). With no state folder the plugins still run and the pane writes are
/// made, as they need no folder, and no file and no line is written (Q11 of #2112's S2 plan). A
/// clock before 1970 is the verb's error before any read ([`now_of`]), and nothing is written.
/// When a grant kept a wake, the writes are followed by a poke of the board's FIFOs in the root's
/// `wake/` ([`crate::push::poke`], #2255), and a poke that fails is the verb's error. Last, a title
/// a grant kept is printed on `out`, the call's one hook output ([`print()`], #2112). `start` is
/// when the call began, before its payload read, and `cut` is whether that read stopped at its
/// bound. The line's `tmux_calls` counts the pane writes it is written before.
pub fn sub(
    env: &Env,
    ev: &HookEvent,
    plugins: &[&dyn Plugin],
    start: Instant,
    cut: bool,
    read: impl FnOnce(&[&str]) -> Result<Vec<String>, String>,
    out: &mut impl Write,
) -> Result<(), String> {
    let now = now_of(super::clock())?;
    let (mode, switches, mut tmux_calls) = if env.in_pane() {
        let (mode, switches) = settings(plugins, read)?;
        (mode, switches, 1u32)
    } else {
        (Mode::Errors, vec![Switch::On; plugins.len()], 0u32)
    };
    let cx = Ctx {
        now,
        pane: env.tmux_pane(),
        config: env.config(),
        said: None,
    };
    let mut said = |pane: &str, format: &str| {
        tmux_calls += 1;
        crate::data::tmux(&["display-message", "-p", "-t", pane, format])
    };
    let mut r = run(ev, &cx, plugins, &switches, &mut said);
    let mut wake = None;
    if let Some(root) = env.root() {
        let call = Call {
            ev,
            pane: env.pane(),
            now,
            cut,
            us: trace::micros(start.elapsed()),
            tmux_calls: tmux_calls.saturating_add(u32::try_from(r.tmux.len()).unwrap_or(u32::MAX)),
        };
        r.ops.extend(trace::op(&call, &r.ran, mode));
        r.ops.extend(trace::sweep(ev, now));
        super::apply::apply(&root, &r.ops);
        wake = r.wake.then(|| root.join("wake"));
    }
    for c in &r.tmux {
        crate::data::tmux_set(&c.iter().map(String::as_str).collect::<Vec<_>>());
    }
    if let Some(dir) = wake {
        crate::push::poke(&dir)?;
    }
    r.title.map_or(Ok(()), |t| print(ev.body.event(), &t, out))
}

/// The hook output that sets the session's title to `title`, for the event `event`, as one line on
/// `out`, alone: Claude Code reads stdout as JSON only when it holds one object and nothing else
/// (<https://code.claude.com/docs/en/hooks>, "JSON output"). UserPromptSubmit's `sessionTitle`
/// "Sets the session title" ("UserPromptSubmit decision control"). A write that fails is the
/// verb's error, as `--abi`'s number is.
fn print(event: Event, title: &str, out: &mut impl Write) -> Result<(), String> {
    let line = serde_json::json!({"hookSpecificOutput": {"hookEventName": event.name(), "sessionTitle": title}});
    writeln!(out, "{line}")
        .and_then(|()| out.flush())
        .map_err(|e| format!("cannot print the session's title: {e}"))
}

/// The call's unix second from `clock` ([`super::clock`]), or the verb's error for a clock before
/// 1970. The trace line's `at` needs that second, so no line can name this fault, and a value in
/// its place would be a fallback (#2112).
fn now_of(clock: Option<u64>) -> Result<u64, String> {
    clock.ok_or_else(|| "the clock is before 1970, so no plugin runs".to_string())
}

/// The trace's mode and each of `plugins`' switches, in their order, as `read` answers for the
/// options it is handed: `@cockpit_trace`, then each plugin's ([`super::plugin::option`]). In the
/// binary `read` is [`crate::data::global_options`], one tmux call, and its failure is in that
/// function's words. A value that names no mode or no switch is an error, and then no plugin runs
/// (ruling 7 on #2119).
fn settings(plugins: &[&dyn Plugin], read: impl FnOnce(&[&str]) -> Result<Vec<String>, String>) -> Result<(Mode, Vec<Switch>), String> {
    let options: Vec<String> = plugins.iter().map(|p| super::plugin::option(p.name())).collect();
    let mut names = vec![trace::OPTION];
    names.extend(options.iter().map(String::as_str));
    let said = read(&names)?;
    let mode = trace::named(&said[0])?;
    let switches = plugins.iter().zip(&said[1..]).map(|(p, v)| super::plugin::switch(p.name(), v));
    Ok((mode, switches.collect::<Result<_, _>>()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hook::Verb;
    use crate::hook::apply::tests::{aged, fixture, own};
    use crate::hook::event::{Event, read};
    use crate::hook::plugin::{Effects, Scope};
    use crate::hook::trace::tests::SESSION;
    use serde_json::{Value, json};
    use std::os::unix::process::ExitStatusExt;
    use std::panic::Location;
    use std::path::Path;
    use std::sync::OnceLock;

    /// A test plugin: its name, its grants, and what its `on` returns, whatever the event.
    struct P(&'static str, &'static [Grant], fn() -> Result<Effects, ()>);

    impl Plugin for P {
        fn name(&self) -> &'static str {
            self.0
        }

        fn grants(&self) -> &'static [Grant] {
            self.1
        }

        fn on(&self, _: &HookEvent, _: &Ctx) -> Result<Effects, ()> {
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

    fn fx(files: Vec<Op>) -> Result<Effects, ()> {
        Ok(Effects {
            files,
            ..Effects::default()
        })
    }

    fn a() -> Result<Effects, ()> {
        fx(vec![op(Dir::Subs, "a")])
    }

    fn b() -> Result<Effects, ()> {
        fx(vec![op(Dir::Subs, "b")])
    }

    /// The context of a call out of a tmux pane, at a fixed second.
    fn at() -> Ctx<'static> {
        Ctx {
            now: 1_793_700_000,
            pane: None,
            config: None,
            said: None,
        }
    }

    /// The pane read of a call out of a tmux pane, which makes none.
    fn unasked(_: &str, _: &str) -> Option<String> {
        unreachable!("a call out of a tmux pane reads no pane")
    }

    /// `verb`'s payload through `plugins`: the writes kept, and the records with each `on`'s time
    /// set to 0.
    fn ops(verb: Verb, payload: &str, plugins: &[&dyn Plugin]) -> (Vec<Op>, Vec<Ran>) {
        let ev = read(verb, payload.as_bytes()).expect("the payload types");
        let r = run(&ev, &at(), plugins, &vec![Switch::On; plugins.len()], &mut unasked);
        (r.ops, r.ran.into_iter().map(|r| Ran { us: 0, ..r }).collect())
    }

    /// The record of a plugin that ran with no drop and no fault, and kept writes in `kept`.
    fn clean(name: &'static str, kept: &[Dir]) -> Ran {
        Ran {
            name,
            us: 0,
            kept: kept.iter().map(|d| Cap::State(Scope::Files(*d))).collect(),
            dropped: vec![],
            fault: None,
            switch: Switch::On,
        }
    }

    /// The read of a call out of a tmux pane, which makes none.
    fn unread(_: &[&str]) -> Result<Vec<String>, String> {
        unreachable!("a call out of a tmux pane reads no mode")
    }

    /// A read that answers `said`, one value for each option it is handed, the trace's first.
    fn says<'a>(said: &'a [&'a str]) -> impl FnOnce(&[&str]) -> Result<Vec<String>, String> + 'a {
        move |names| {
            assert_eq!(names.len(), said.len(), "{names:?}");
            Ok(said.iter().map(|s| s.to_string()).collect())
        }
    }

    /// `plugins` through [`sub`] on a SubagentStart of the session [`SESSION`], a UUID, with the
    /// state folder `dir`, out of a tmux pane.
    fn subbed(dir: &Path, plugins: &[&dyn Plugin]) -> Result<(), String> {
        let p = format!(r#"{{"session_id":"{SESSION}"}}"#);
        let ev = read(Verb::SubStart, p.as_bytes()).expect("the payload types");
        let env = Env::state_home(dir.to_str().expect("a utf-8 temp dir"));
        sub(&env, &ev, plugins, Instant::now(), false, unread, &mut std::io::sink())
    }

    /// [`subbed`] in the tmux pane %5, with the trace's mode and the switches `opts` gives.
    fn paned(dir: &Path, plugins: &[&dyn Plugin], opts: impl FnOnce(&[&str]) -> Result<Vec<String>, String>) -> Result<(), String> {
        let p = format!(r#"{{"session_id":"{SESSION}"}}"#);
        let ev = read(Verb::SubStart, p.as_bytes()).expect("the payload types");
        let env = Env::in_pane_of(dir.to_str().expect("a utf-8 temp dir"), "%5");
        sub(&env, &ev, plugins, Instant::now(), false, opts, &mut std::io::sink())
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
        fn rogue() -> Result<Effects, ()> {
            fx(vec![op(Dir::Accounts, "x"), op(Dir::Subs, "a"), op(Dir::Accounts, "y")])
        }
        let (got, ran) = ops(Verb::SubStart, S1, &[&P("rogue", START, rogue)]);
        assert_eq!(got, vec![op(Dir::Subs, "a")]);
        let record = Ran {
            name: "rogue",
            us: 0,
            kept: vec![Cap::State(Scope::Files(Dir::Subs))],
            dropped: vec![Cap::State(Scope::Files(Dir::Accounts))],
            fault: None,
            switch: Switch::On,
        };
        assert_eq!(ran, vec![record]);
    }

    #[test]
    fn a_plugins_error_drops_its_effects_and_the_others_still_apply() {
        let (fails, next) = (P("fails", START, || Err(())), P("next", START, a));
        let (got, ran) = ops(Verb::SubStart, S1, &[&fails, &next]);
        assert_eq!(got, vec![op(Dir::Subs, "a")]);
        let failed = Ran {
            name: "fails",
            us: 0,
            kept: vec![],
            dropped: vec![],
            fault: Some(Fault::Error),
            switch: Switch::On,
        };
        assert_eq!(ran, vec![failed, clean("next", &[Dir::Subs])]);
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

    /// #2119, ruling 5: a write beyond a plugin's grant is a fault the trace line holds, and the
    /// verb is done after the writes the grant allows. The subs/ row is on disk, accounts/ gets
    /// nothing, and the line names the drop.
    #[test]
    fn a_plugins_fault_is_traced_and_the_verb_is_done() {
        let f = fixture("dispatch-fault");
        assert_eq!(subbed(&f.0, &[&P("rogue", START, spills)]), Ok(()));
        let root = f.0.join("tmux-cockpit");
        assert_eq!(std::fs::read_to_string(root.join("subs/s1.log")).ok().as_deref(), Some("a\n"));
        assert!(!root.join("accounts").exists());
        assert_eq!(traced(&root)["plugins"][0]["dropped"], json!(["accounts"]));
    }

    fn spills() -> Result<Effects, ()> {
        fx(vec![op(Dir::Subs, "a\n"), op(Dir::Accounts, "x\n")])
    }

    /// #2119: a call with a fault leaves one trace line in `trace/<session_id>.jsonl`, beside the
    /// writes the grants allow: an entry for each plugin, in order, with the folders of
    /// its kept and dropped writes. The verb is done.
    #[test]
    fn a_plugins_fault_leaves_one_trace_line_after_the_others_write() {
        let f = fixture("dispatch-trace");
        assert_eq!(subbed(&f.0, &[&P("rogue", START, spills), &P("next", START, b)]), Ok(()));
        let root = f.0.join("tmux-cockpit");
        assert_eq!(std::fs::read_to_string(root.join("subs/s1.log")).ok().as_deref(), Some("a\nb"));
        let want = json!({
            "schema_version": trace::VERSION, "at": 0, "session": crate::msg::hex_of(SESSION),
            "event": "SubagentStart", "cut": false, "us": 0, "tmux_calls": 0,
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
    /// (#1921), and the `subs/` row is still written. The fault is then lost, and the verb is done.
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
        assert_eq!(subbed(&f.0, &[&P("rogue", START, spills)]), Ok(()));
        assert_eq!(std::fs::read_to_string(root.join("subs/s1.log")).ok().as_deref(), Some("a\n"));
        assert_eq!(std::fs::read_dir(&held).unwrap().count(), 0);
    }

    /// #2119: a plugin that plans writes beyond its grant in two folders. Its record and its trace
    /// line keep them in [`Dir::ALL`]'s order.
    #[test]
    fn a_drop_in_two_folders_is_traced_in_folder_order() {
        fn two() -> Result<Effects, ()> {
            fx(vec![op(Dir::Accounts, "x\n"), op(Dir::Writes, "y\n"), op(Dir::Subs, "a\n")])
        }
        let ran = ops(Verb::SubStart, S1, &[&P("two", START, two)]).1;
        let record = Ran {
            dropped: vec![Cap::State(Scope::Files(Dir::Writes)), Cap::State(Scope::Files(Dir::Accounts))],
            ..clean("two", &[Dir::Subs])
        };
        assert_eq!(ran, vec![record]);
        let f = fixture("dispatch-two");
        assert_eq!(subbed(&f.0, &[&P("two", START, two)]), Ok(()));
        let line = traced(&f.0.join("tmux-cockpit"));
        assert_eq!(line["plugins"][0]["dropped"], json!(["writes", "accounts"]));
    }

    /// A grant of the session's title on UserPromptSubmit, and one of nothing on it.
    static TITLES: &[Grant] = &[Grant {
        event: Event::UserPromptSubmit,
        matcher: None,
        caps: &[Cap::Context],
    }];
    static BARE: &[Grant] = &[Grant {
        event: Event::UserPromptSubmit,
        matcher: None,
        caps: &[],
    }];

    fn title_one() -> Result<Effects, ()> {
        Ok(Effects {
            title: Some("one".into()),
            ..Effects::default()
        })
    }

    fn title_two() -> Result<Effects, ()> {
        Ok(Effects {
            title: Some("two".into()),
            ..Effects::default()
        })
    }

    /// A UserPromptSubmit through `plugins`, each switched as `switches` says: the title kept, and
    /// the records with each `on`'s time set to 0.
    fn titled(plugins: &[&dyn Plugin], switches: &[Switch]) -> (Option<String>, Vec<Ran>) {
        let p = r#"{"session_id":"s1","hook_event_name":"UserPromptSubmit","prompt":"go"}"#;
        let ev = read(Verb::Session, p.as_bytes()).expect("the payload types");
        let r = run(&ev, &at(), plugins, switches, &mut unasked);
        (r.title, r.ran.into_iter().map(|r| Ran { us: 0, ..r }).collect())
    }

    /// #2112: a title is kept only under a grant of [`Cap::Context`], and only the first one in
    /// plugin order. A title with no such grant, a second title, and an observed plugin's title
    /// are each dropped and named `title` in that plugin's record.
    #[test]
    fn a_title_is_kept_under_context_alone_and_the_first_one_wins() {
        let r = |name: &'static str, kept: &[Cap], dropped: &[Cap], switch: Switch| Ran {
            name,
            us: 0,
            kept: kept.to_vec(),
            dropped: dropped.to_vec(),
            fault: None,
            switch,
        };
        let on = Switch::On;
        assert_eq!(
            titled(&[&P("one", TITLES, title_one)], &[on]),
            (Some("one".into()), vec![r("one", &[Cap::Context], &[], on)])
        );
        assert_eq!(
            titled(&[&P("bare", BARE, title_one)], &[on]),
            (None, vec![r("bare", &[], &[Cap::Context], on)])
        );
        assert_eq!(
            titled(&[&P("one", TITLES, title_one), &P("two", TITLES, title_two)], &[on, on]),
            (
                Some("one".into()),
                vec![r("one", &[Cap::Context], &[], on), r("two", &[], &[Cap::Context], on)]
            )
        );
        let observe = Switch::Observe;
        assert_eq!(
            titled(&[&P("one", TITLES, title_one)], &[observe]),
            (None, vec![r("one", &[], &[Cap::Context], observe)])
        );
    }

    /// A stdout that refuses every write, as a closed pipe does.
    struct Closed;

    impl Write for Closed {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }
    }

    /// #2112: a kept title is one line on stdout, the hook output that sets the session's title for
    /// the event, and nothing else. A stdout that refuses it is the verb's error.
    #[test]
    fn a_kept_title_is_one_line_and_a_closed_stdout_fails_the_verb() {
        let mut out: Vec<u8> = Vec::new();
        assert_eq!(print(Event::UserPromptSubmit, "fix-the-boards", &mut out), Ok(()));
        let want = r#"{"hookSpecificOutput":{"hookEventName":"UserPromptSubmit","sessionTitle":"fix-the-boards"}}"#;
        assert_eq!(String::from_utf8(out).expect("utf-8"), format!("{want}\n"));
        assert!(print(Event::UserPromptSubmit, "x", &mut Closed).is_err());
    }

    /// #2119: a line's times are measured. A plugin whose `on` takes 2 ms has an entry of at least
    /// 2000 microseconds, and the call, which holds that `on`, takes as long. Lower bounds alone, so
    /// load cannot fail the row.
    #[test]
    fn a_line_times_each_plugins_on_and_the_call() {
        let naps = P("naps", START, || {
            std::thread::sleep(std::time::Duration::from_millis(2));
            Err(())
        });
        let f = fixture("dispatch-us");
        assert_eq!(subbed(&f.0, &[&naps]), Ok(()));
        let line = line_in(&f.0.join("tmux-cockpit"));
        let us = |v: &Value| v.as_u64().expect("a time in microseconds");
        assert!(us(&line["plugins"][0]["us"]) >= 2000, "the plugin's on: {line}");
        assert!(us(&line["us"]) >= 2000, "the call: {line}");
    }

    /// #2119: in a tmux pane the mode decides. `off` writes no line for a call with a fault, which
    /// then leaves no sign: the verb is done after its writes. `on` writes one for a clean call,
    /// which names the pane and the one tmux call that read the mode.
    #[test]
    fn in_a_pane_off_writes_no_line_for_a_fault_and_on_one_for_a_clean_call() {
        let f = fixture("dispatch-off");
        assert_eq!(paned(&f.0, &[&P("rogue", START, spills)], says(&["off", ""])), Ok(()));
        let root = f.0.join("tmux-cockpit");
        assert_eq!(std::fs::read_to_string(root.join("subs/s1.log")).ok().as_deref(), Some("a\n"));
        assert!(!root.join("trace").exists());
        let f = fixture("dispatch-on");
        assert_eq!(paned(&f.0, &[&P("next", START, a)], says(&["on", ""])), Ok(()));
        let line = traced(&f.0.join("tmux-cockpit"));
        let names = (&line["pane"], &line["tmux_calls"], &line["plugins"][0]["name"]);
        assert_eq!(names, (&json!("%5"), &json!(1), &json!("next")), "{line}");
    }

    /// #2119, ruling 7: a read of the mode that fails runs no plugin and writes nothing, and its
    /// words are the verb's error.
    #[test]
    fn a_failed_read_of_the_mode_runs_no_plugin_and_writes_nothing() {
        let f = fixture("dispatch-unread");
        let why = "tmux gave no @cockpit_trace, @cockpit_plugin_next: no server running on /zz".to_string();
        assert_eq!(paned(&f.0, &[&P("next", START, a)], |_| Err(why.clone())), Err(why));
        assert!(!f.0.join("tmux-cockpit").exists());
    }

    /// #2119: an `off` plugin does not run, and the plugin after it still writes. With `on` the
    /// line names the first plugin's switch, with no time, folder or fault, then the second's entry.
    #[test]
    fn an_off_plugin_does_not_run_and_the_next_still_writes() {
        let f = fixture("dispatch-switch-off");
        let plugins: [&dyn Plugin; 2] = [&P("fails", START, || Err(())), &P("next", START, a)];
        assert_eq!(paned(&f.0, &plugins, says(&["on", "off", ""])), Ok(()));
        let root = f.0.join("tmux-cockpit");
        assert_eq!(std::fs::read_to_string(root.join("subs/s1.log")).ok().as_deref(), Some("a"));
        let want = json!([
            {"name": "fails", "us": 0, "effects": [], "dropped": [], "switch": "off"},
            {"name": "next", "us": 0, "effects": ["subs"], "dropped": []}
        ]);
        assert_eq!(traced(&root)["plugins"], want);
    }

    /// #2119: an observed plugin runs, and each write it plans is dropped and named, beside its
    /// switch. So under the default `errors` its call leaves a line, and nothing is written in subs/.
    #[test]
    fn an_observed_plugin_runs_and_its_writes_are_dropped_and_named() {
        let f = fixture("dispatch-switch-observe");
        assert_eq!(paned(&f.0, &[&P("next", START, a)], says(&["", "observe"])), Ok(()));
        let root = f.0.join("tmux-cockpit");
        assert!(!root.join("subs").exists());
        let want = json!([{"name": "next", "us": 0, "effects": [], "dropped": ["subs"], "switch": "observe"}]);
        assert_eq!(traced(&root)["plugins"], want);
    }

    /// #2112: a clock before 1970 is the verb's error, as no trace line can name it. A clock after
    /// 1970 gives its second.
    #[test]
    fn a_clock_before_1970_is_the_verbs_error() {
        assert_eq!(now_of(Some(5)), Ok(5));
        assert_eq!(now_of(None), Err("the clock is before 1970, so no plugin runs".to_string()));
    }

    /// #2119: the one read asks for `@cockpit_trace`, then each plugin's switch, in plugin order.
    #[test]
    fn the_read_names_the_trace_and_each_plugins_switch_in_order() {
        let f = fixture("dispatch-switch-names");
        let mut asked = Vec::new();
        let opts = |names: &[&str]| -> Result<Vec<String>, String> {
            asked = names.iter().map(|n| n.to_string()).collect();
            Ok(vec![String::new(); names.len()])
        };
        assert_eq!(paned(&f.0, &[&P("first", START, a), &P("second", START, b)], opts), Ok(()));
        assert_eq!(asked, ["@cockpit_trace", "@cockpit_plugin_first", "@cockpit_plugin_second"]);
    }

    /// #2112, Q11 of the S2 plan: a call with no state folder still reads the mode and the switches
    /// in a pane and runs the plugins, as a pane write needs no folder. It writes no file.
    #[test]
    fn a_call_with_no_state_folder_reads_the_mode_and_writes_no_file() {
        let p = format!(r#"{{"session_id":"{SESSION}"}}"#);
        let ev = read(Verb::SubStart, p.as_bytes()).expect("the payload types");
        let env = Env::in_pane_of("rel", "%5");
        let mut asked = Vec::new();
        let opts = |names: &[&str]| -> Result<Vec<String>, String> {
            asked = names.iter().map(|n| n.to_string()).collect();
            Ok(vec![String::new(); names.len()])
        };
        let next: &[&dyn Plugin] = &[&P("next", START, a)];
        assert_eq!(sub(&env, &ev, next, Instant::now(), false, opts, &mut std::io::sink()), Ok(()));
        assert_eq!(asked, ["@cockpit_trace", "@cockpit_plugin_next"]);
        assert!(!Path::new("rel").exists());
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
        assert_eq!(paned(&f.0, &[&P("next", START, a)], says(&["on", ""])), Ok(()));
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
        let none: &[&dyn Plugin] = &[];
        assert_eq!(
            sub(&env, &end, none, Instant::now(), false, says(&["off"]), &mut std::io::sink()),
            Ok(())
        );
        want.retain(|n| !n.starts_with("old."));
        assert_eq!(left(), want);
    }

    /// Where `boom` panicked, kept by `panic_here` first, so the child compares boom's whole entry.
    static BOOM_AT: OnceLock<&'static Location<'static>> = OnceLock::new();

    /// Panics at its caller's call, which it keeps in `BOOM_AT` first: under `#[track_caller]` the
    /// panic and `Location::caller` both name that call.
    #[track_caller]
    fn panic_here() -> ! {
        let _ = BOOM_AT.set(Location::caller());
        panic!("zz boom");
    }

    fn boom() -> Result<Effects, ()> {
        panic_here()
    }

    fn resumes() -> Result<Effects, ()> {
        std::panic::resume_unwind(Box::new("zz resumed"))
    }

    fn spawns() -> Result<Effects, ()> {
        let _ = std::thread::spawn(worker).join();
        fx(vec![])
    }

    fn worker() {
        panic!("zz thread");
    }

    const CHILD: &str = "hook::dispatch::tests::child";

    /// The child half of the rows below, run by `crate::panics::tests::run`. With `PANICS_CHILD`
    /// unset it returns, so a plain run passes it. Each mode installs the hook first, as main does.
    /// `caught:<dir>` runs `boom`, `resumes` and then `next` through [`subbed`] with the state
    /// folder `dir`, which the row made and removes, and checks that the verb is done and that the
    /// trace line holds both faults. `after` runs `boom`, then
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
            let resumes = P("resumes", START, resumes);
            assert_eq!(subbed(Path::new(dir), &[&boom, &resumes, &next]), Ok(()));
            let at = BOOM_AT.get().expect("boom ran").to_string();
            let want = json!([
                {"name": "boom", "us": 0, "effects": [], "dropped": [], "fault": {"kind": "panic", "at": at}},
                {"name": "resumes", "us": 0, "effects": [], "dropped": [], "fault": {"kind": "panic"}},
                {"name": "next", "us": 0, "effects": ["subs"], "dropped": []}
            ]);
            assert_eq!(traced(&Path::new(dir).join("tmux-cockpit"))["plugins"], want);
        } else if mode == "after" {
            let ran = ops(Verb::SubStart, S1, &[&boom]).1;
            let caught = ran.len() == 1 && matches!(ran[0].fault, Some(Fault::Panic(_)));
            assert!(caught, "boom was not caught");
            panic!("zz after");
        } else {
            ops(Verb::SubStart, S1, &[&boom, &P("spawns", START, spawns)]);
        }
    }

    /// #2119: a plugin's panic is caught and traced, and the verb is done after the writes the
    /// others keep. The child checks the line: boom's fault, with the panic's file, line and
    /// column, then the fault of `resumes`, which runs no hook, so it has no place, not one left
    /// from boom, then `next`'s entry. And `next`'s row is on disk. The hook returns before std's
    /// message, and the verb prints nothing, so stderr stays empty.
    #[test]
    fn a_plugins_panic_is_traced_and_the_others_still_write() {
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
        let (got, ran) = ops(Verb::SubStart, S1, &[&resumes, &P("next", START, a)]);
        assert_eq!(got, vec![op(Dir::Subs, "a")]);
        let resumed = Ran {
            name: "resumes",
            us: 0,
            kept: vec![],
            dropped: vec![],
            fault: Some(Fault::Panic(None)),
            switch: Switch::On,
        };
        assert_eq!(ran, vec![resumed, clean("next", &[Dir::Subs])]);
    }

    /// A grant of the board's wake on SubagentStart, the event [`subbed`] and [`paned`] send.
    static WAKES: &[Grant] = &[Grant {
        event: Event::SubagentStart,
        matcher: None,
        caps: &[Cap::State(Scope::Board)],
    }];

    fn wake() -> Result<Effects, ()> {
        Ok(Effects {
            wake: true,
            ..Effects::default()
        })
    }

    /// `verb`'s `payload` through `plugins` with each one's `switch`: whether a wake was kept, and
    /// the records with each `on`'s time set to 0.
    fn woke(verb: Verb, payload: &str, plugins: &[&dyn Plugin], switches: &[Switch]) -> (bool, Vec<Ran>) {
        let ev = read(verb, payload.as_bytes()).expect("the payload types");
        let r = run(&ev, &at(), plugins, switches, &mut unasked);
        (r.wake, r.ran.into_iter().map(|r| Ran { us: 0, ..r }).collect())
    }

    /// The record of a plugin switched `on` that ran with no fault, which kept `kept` and dropped
    /// `dropped`.
    fn rec(name: &'static str, kept: &[Scope], dropped: &[Scope]) -> Ran {
        Ran {
            name,
            us: 0,
            kept: kept.iter().copied().map(Cap::State).collect(),
            dropped: dropped.iter().copied().map(Cap::State).collect(),
            fault: None,
            switch: Switch::On,
        }
    }

    /// #2255: a grant of the board keeps a plugin's wake, and a grant of folders alone drops it and
    /// names it. An observed plugin's wake is dropped and named, and an `off` one asks none: its
    /// record holds its switch alone.
    #[test]
    fn a_wake_is_kept_under_a_board_grant_and_dropped_and_named_beyond_one() {
        let (wakes, files) = (P("wakes", WAKES, wake), P("files", START, wake));
        assert_eq!(
            woke(Verb::SubStart, S1, &[&wakes], &[Switch::On]),
            (true, vec![rec("wakes", &[Scope::Board], &[])])
        );
        assert_eq!(
            woke(Verb::SubStart, S1, &[&files], &[Switch::On]),
            (false, vec![rec("files", &[], &[Scope::Board])])
        );
        let observed = woke(Verb::SubStart, S1, &[&wakes], &[Switch::Observe]);
        let dropped = Ran {
            switch: Switch::Observe,
            ..rec("wakes", &[], &[Scope::Board])
        };
        assert_eq!(observed, (false, vec![dropped]));
        let off = Ran {
            switch: Switch::Off,
            ..rec("wakes", &[], &[])
        };
        assert_eq!(woke(Verb::SubStart, S1, &[&wakes], &[Switch::Off]), (false, vec![off]));
    }

    /// A grant of the pane's options on SubagentStart.
    static PANE: &[Grant] = &[Grant {
        event: Event::SubagentStart,
        matcher: None,
        caps: &[Cap::State(Scope::PaneOpts)],
    }];

    fn sets() -> Result<Effects, ()> {
        Ok(Effects {
            tmux: vec![["set-option", "-p", "@x", "1"].map(String::from).to_vec()],
            ..Effects::default()
        })
    }

    /// #2112: a plugin's pane writes are kept only under a grant of the pane's options. Under a
    /// grant of folders alone they are dropped and named `pane`, and so are an observed plugin's.
    #[test]
    fn a_pane_write_without_pane_opts_is_dropped_and_named() {
        let ev = read(Verb::SubStart, S1.as_bytes()).expect("the payload types");
        let dispatched = |g: &'static [Grant], s: Switch| {
            let r = run(&ev, &at(), &[&P("sets", g, sets)], &[s], &mut unasked);
            (r.tmux, r.ran.into_iter().map(|r| Ran { us: 0, ..r }).collect::<Vec<_>>())
        };
        let want = sets().map(|fx| fx.tmux).expect("the plan");
        assert_eq!(dispatched(PANE, Switch::On), (want, vec![rec("sets", &[Scope::PaneOpts], &[])]));
        assert_eq!(dispatched(START, Switch::On), (vec![], vec![rec("sets", &[], &[Scope::PaneOpts])]));
        let observed = Ran {
            switch: Switch::Observe,
            ..rec("sets", &[], &[Scope::PaneOpts])
        };
        assert_eq!(dispatched(PANE, Switch::Observe), (vec![], vec![observed]));
    }

    /// #2255, #2112: the wake plugin asks the board's wake on SessionStart and UserPromptSubmit,
    /// `session`'s events, and on Stop, sub-reconcile's, and its grants keep it. `session`'s
    /// CwdChanged and the other sub verbs do not run it.
    #[test]
    fn the_wake_plugin_wakes_the_board_on_start_prompt_and_stop_alone() {
        let all = crate::hook::plugins::ALL;
        let on = vec![Switch::On; all.len()];
        let named = |e: &str| format!(r#"{{"session_id":"s1","hook_event_name":"{e}"}}"#);
        let (start, prompt, cwd) = (named("SessionStart"), named("UserPromptSubmit"), named("CwdChanged"));
        for (verb, p) in [
            (Verb::Session, start.as_str()),
            (Verb::Session, prompt.as_str()),
            (Verb::SubReconcile, S1),
        ] {
            let (got, ran) = woke(verb, p, all, &on);
            assert!(got, "{p} {ran:?}");
            assert!(ran.contains(&rec("wake", &[Scope::Board], &[])), "{p} {ran:?}");
        }
        let subs = [Verb::SubStart, Verb::SubStop, Verb::SubIdle, Verb::SubEnd, Verb::SubTaskstop];
        for (verb, p) in [(Verb::Session, cwd.as_str())].into_iter().chain(subs.map(|v| (v, S1))) {
            let (got, ran) = woke(verb, p, all, &on);
            assert!(!got && ran.iter().all(|r| r.name != "wake"), "{verb:?} {p} {ran:?}");
        }
    }

    /// A FIFO at `p`, opened for reading without waiting for a writer, as the poller holds one.
    fn fifo(p: &Path) -> std::fs::File {
        use std::os::unix::fs::OpenOptionsExt;
        let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).expect("no NUL in a temp path");
        // SAFETY: mkfifo on a NUL-terminated path this test owns.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0, "{p:?}");
        let mut o = std::fs::OpenOptions::new();
        o.read(true).custom_flags(libc::O_NONBLOCK).open(p).expect("the FIFO opens")
    }

    /// #2255: a kept wake pokes each FIFO in the root's `wake/` once the writes are made, and an
    /// observed one pokes none, though its call is done.
    #[test]
    fn a_kept_wake_pokes_the_fifos_in_wake_and_an_observed_one_does_not() {
        use std::io::Read;
        let f = fixture("dispatch-wake");
        let dir = f.0.join("tmux-cockpit/wake");
        own(&f.0.join("tmux-cockpit"));
        own(&dir);
        let mut reader = fifo(&dir.join("1.0"));
        let mut b = [0u8; 8];
        assert_eq!(subbed(&f.0, &[&P("start", START, a), &P("wakes", WAKES, wake)]), Ok(()));
        assert!(f.0.join("tmux-cockpit/subs/s1.log").exists());
        assert_eq!(reader.read(&mut b).expect("a byte"), 1);
        assert_eq!(paned(&f.0, &[&P("wakes", WAKES, wake)], says(&["", "observe"])), Ok(()));
        assert_eq!(reader.read(&mut b).expect("an end, no byte"), 0);
    }

    /// #2255: a wake whose poke fails is the verb's error, with the poke's words, and the writes
    /// before it stay made.
    #[test]
    fn a_poke_that_fails_is_the_verbs_error() {
        let f = fixture("dispatch-wake-fails");
        let root = f.0.join("tmux-cockpit");
        own(&root);
        std::fs::write(root.join("wake"), "").expect("a file where the folder goes");
        let got = subbed(&f.0, &[&P("start", START, a), &P("wakes", WAKES, wake)]);
        let why = got.expect_err("the poke fails");
        assert!(why.starts_with(&format!("cannot read {}: ", root.join("wake").display())), "{why}");
        assert!(root.join("subs/s1.log").exists());
    }

    /// #2255: an observed wake is named `board` in its entry's dropped list, beside its switch.
    #[test]
    fn an_observed_wake_is_named_board_in_the_line() {
        let f = fixture("dispatch-wake-observe");
        assert_eq!(paned(&f.0, &[&P("wakes", WAKES, wake)], says(&["", "observe"])), Ok(()));
        let mut entry = json!({"name": "wakes", "us": 0, "effects": [], "dropped": ["board"]});
        entry["switch"] = json!("observe");
        let want = json!([entry]);
        assert_eq!(traced(&f.0.join("tmux-cockpit"))["plugins"], want);
    }
}
