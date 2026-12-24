//! The dispatcher (#2112, #2119): one event through each plugin that holds a grant for it, in
//! the compiled order of [`super::plugins::ALL`], but a plugin its switch turns `off`. A plugin's
//! writes, pane writes and wake beyond its grant are dropped, all of an observed plugin's, and all
//! of a plugin whose `on` fails or panics. A state is kept only whole, under a grant of the pane,
//! its sums and the board, one a plugin, and the dispatch sends each kept one in plugin order
//! (#2112). Each drop, failure
//! and panic is one fault, and the plugins after it still run. `on` runs through
//! [`crate::panics::in_plugin`], so its panic is caught, and a panic anywhere else still ends the
//! process by SIGABRT. [`sub`] is the work of a `sub-*` verb and of `session` around it, which
//! reads `@cockpit_trace` and the switches in one tmux call, made again when tmux cut its answer
//! ([`crate::data::reread`]), and writes the trace line the mode asks for ([`super::trace`]). A fault is that line's alone, and the verb is still done (ruling 5 on
//! #2119).
use super::env::Env;
use super::event::HookEvent;
use super::plan::{Dir, Op};
use super::plugin::{Cap, Ctx, Grant, Plugin, Scope, Switch};
use super::trace::{self, Call, Mode};
use crate::panestate::alone;
use std::io::Write;
use std::time::Instant;

/// What one event's dispatch made: the writes and the pane writes the plugins returned within
/// their grants, in plugin order, whether a grant kept a wake, the states the grants kept, each
/// plugin's in plugin order, what the plugins granted the pane's options say and the line each of
/// them plans for stdout, with its plugin's name, in plugin order (an observed plugin's are
/// dropped), and so the start note each of them plans (#2672), the tmux calls the plugins made
/// themselves ([`super::plugin::Effects::calls`]), and
/// one record for each plugin that holds a grant for the event, in plugin order, an `off` one too.
#[derive(Default)]
pub struct Run {
    pub ops: Vec<Op>,
    pub tmux: Vec<Vec<String>>,
    pub wake: bool,
    pub state: Vec<crate::panestate::Req>,
    pub said: Vec<String>,
    pub out: Vec<(&'static str, serde_json::Value)>,
    pub notes: Vec<(&'static str, crate::msg::Note)>,
    pub calls: u32,
    pub ran: Vec<Ran>,
}

/// One plugin's turn at an event ([`run`]): its name, the microseconds its `on` took, what its
/// grant kept and what it planned beyond its grant, folders, the pane, the sums and the wake
/// ([`folders`]),
/// its fault when its `on` failed or panicked, and its switch. A record never holds both a drop and a fault,
/// as only an `on` that returns its writes can plan one beyond its grant. An `off` plugin's record
/// holds its name and switch alone, as it did not run.
#[derive(Debug, PartialEq)]
pub struct Ran {
    pub name: &'static str,
    pub us: u64,
    pub kept: Vec<Scope>,
    pub dropped: Vec<Scope>,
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
/// ([`Plugin::reads`]), in a tmux pane, `said` answers it for that pane, and the answer goes in the
/// plugin's [`Ctx`], with whether its grant keeps pane writes ([`Grant::sets`]). A state is kept
/// when the grant holds it ([`Grant::states`]) and the call has a pane, after the states plugins
/// before it kept. Any other state is dropped whole and named `pane`, `fleet` and `board`. What a
/// plugin says is kept when its grant holds the pane's options, whether it planned pane writes or
/// none (#2112). Its stdout line and its start note follow what it says.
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
        let answer = p.reads(ev.body.event()).zip(cx.pane).and_then(|(format, pane)| said(pane, format));
        let cx = Ctx {
            said: answer.as_deref(),
            sets: g.sets(),
            ..*cx
        };
        let done = crate::panics::in_plugin(|| p.on(ev, &cx));
        let us = trace::micros(clock.elapsed());
        let (kept, dropped, fault) = match done {
            Ok(Ok(fx)) => {
                run.calls = run.calls.saturating_add(fx.calls);
                let (kept, beyond): (Vec<Op>, Vec<Op>) = fx.files.into_iter().partition(|op| g.holds(op));
                let sets = !fx.tmux.is_empty();
                let set = sets && g.sets();
                let woke = fx.wake && g.wakes();
                let may = g.states() && cx.pane.is_some();
                let lost = fx.state.is_some() && !may;
                let stated = fx.state.filter(|_| may);
                let st = stated.is_some();
                let kept_in = folders(&kept, set || st, st, woke || st);
                run.ops.extend(kept);
                if set {
                    run.tmux.extend(fx.tmux);
                }
                if g.sets() {
                    run.said.extend(fx.say);
                    run.out.extend(fx.out.map(|o| (p.name(), o)));
                    run.notes.extend(fx.note.map(|n| (p.name(), n)));
                }
                run.wake |= woke;
                run.state.extend(stated);
                (
                    kept_in,
                    folders(&beyond, (sets && !set) || lost, lost, (fx.wake && !woke) || lost),
                    None,
                )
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
/// the sums when `fleet`, and the board when `wake`.
fn folders(ops: &[Op], pane: bool, fleet: bool, wake: bool) -> Vec<Scope> {
    let dirs = Dir::ALL.into_iter().filter(|d| ops.iter().any(|op| op.dir() == *d));
    let rest = [
        pane.then_some(Scope::PaneOpts),
        fleet.then_some(Scope::FleetOpts),
        wake.then_some(Scope::Board),
    ];
    dirs.map(Scope::Files).chain(rest.into_iter().flatten()).collect()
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
/// ([`Env::in_pane`]) it first reads the trace's mode, each plugin's switch and the pane read of
/// each plugin that holds a grant for the event and names one ([`Plugin::reads`]), all in the one
/// call `read` makes ([`settings`], #2112). Out of one the mode is `errors` and every switch `on`,
/// with no read. Then `ev` goes through `plugins` ([`run`]), each pane read answered from that
/// call. The writes their grants allow and, after them, the trace line the
/// mode asks for ([`trace::op`]) are made in the hook's folders ([`super::apply`]), and at
/// SessionEnd the trace's sweep, in every mode ([`trace::sweep`]). Then the pane writes and the
/// states the grants kept, in plugin order, the one that owns it with the pane's own part, as the
/// pane is the hook's own, go in one tmux call, and each state sent alone, the recount and a
/// hand-over's running, in a call of its own after it ([`crate::panestate::send_with`], #2398, #2112), then
/// at SessionEnd the folder the session
/// found comes back ([`put_back`]), and after the agent view's relay that marks the pane the
/// poller for the hook's config dir starts ([`crate::poll::ensure_one`], #174), and a call tmux
/// refuses or does not answer, or a start that cannot run, is the verb's error, after
/// the files and the line are written. A plugin's fault is in the trace line alone,
/// and the verb is done (ruling 5 on #2119): with `off`, or a line that cannot be written, the
/// fault leaves no sign. A read that
/// fails, or names no mode or no switch, is the verb's error before any plugin runs, and nothing is
/// written (ruling 7 on #2119). With no state folder the plugins still run and the pane writes are
/// made, as they need no folder, and no file and no line is written (Q11 of #2112's S2 plan). A
/// clock before 1970 is the verb's error before any read ([`super::now`]), and nothing is written.
/// When a grant kept a wake, the writes are followed by a poke of the board's FIFOs in the root's
/// `wake/` ([`crate::push::poke`], #2255), and a poke that fails is the verb's error too, after the
/// state's. At a turn's edge, a prompt, a Stop or a new session's off, a poke that woke no poller,
/// none reading or a poke that failed, is followed by the heal of the panes whose claude is gone
/// ([`crate::panestate::heal`], #2711), whose refused list or call is the verb's error too. With
/// no poke, no state folder or no wake kept, there is no heal. Last, what a plugin granted the
/// pane's options and not observed says is the verb's error, once the writes are made (#2112). Before that, the one line such a plugin planned for
/// stdout is written to `out`, once the writes, the states and the poke are done, whatever they
/// returned. A start note such a plugin planned is made then, after the heal, as its line
/// ([`crate::msg::start_note`], #2672), and mail it cannot list is the verb's error, though the note's
/// process sentences still print. A write
/// that fails, or lines from two plugins, is the verb's error, and then nothing is printed. `start` is
/// when the call began, before its payload read, and `cut` is whether that read stopped at its
/// bound. `faulted` is whether the walk to the claude above the hook faulted, which the plugins'
/// [`Ctx`] carries (#1992, #2112). The one read also gives `@cockpit_rewake_cap`'s global value
/// to each plugin's [`Ctx`] ([`super::review::REWAKE_CAP`]). The line's `tmux_calls` counts each
/// try of the read, made again when tmux cut its answer ([`crate::data::reread`], #2699), the one
/// call of the pane writes and the states, each state sent alone, a put back's read and write, the
/// start's read of its slot, which it is written before, and the calls a plugin made itself
/// ([`Run::calls`]), review-gate's drain. The calls of a start that runs a poller are not counted,
/// nor the heal's, made after the line,
/// and neither are a plugin's own reads, as review-gate's label for a line it says
/// ([`crate::data::label_of`]): a display-message, and the first time in a process the agent
/// list's show-option, nor a start note's pane list. The line is written before the states are
/// sent, so a state write sent again after a cut (#2719, [`crate::panestate::send_with`]) is not counted either.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub fn sub(
    env: &Env,
    ev: &HookEvent,
    plugins: &[&dyn Plugin],
    start: Instant,
    cut: bool,
    faulted: bool,
    read: impl FnOnce(&[&str], Option<&str>, &[&str]) -> Result<(Vec<String>, Vec<String>, u32), crate::data::Fault>,
    out: &mut dyn Write,
) -> Result<(), crate::data::Fault> {
    let at = super::now(super::clock())?;
    let (now, us) = (at.as_secs(), u64::try_from(at.as_micros()).unwrap_or(u64::MAX));
    let pane = env.tmux_pane();
    let reads: Vec<&'static str> = match pane {
        Some(_) => plugins
            .iter()
            .filter(|p| grant(**p, ev).is_some())
            .filter_map(|p| p.reads(ev.body.event()))
            .collect(),
        None => Vec::new(),
    };
    let (s, tmux_calls) = if env.in_pane() {
        settings(plugins, pane, &reads, read)?
    } else {
        let s = Settings {
            mode: Mode::Errors,
            switches: vec![Switch::On; plugins.len()],
            cap: String::new(),
            answers: Vec::new(),
        };
        (s, 0u32)
    };
    let (mode, switches, answers) = (s.mode, s.switches, s.answers);
    let root = env.root();
    let cx = Ctx {
        now,
        us,
        pane,
        config: env.config(),
        said: None,
        tmux_review: env.tmux_review(),
        root: root.as_deref(),
        tmux: env.tmux(),
        rewake_cap: &s.cap,
        sets: false,
        faulted,
        claude_pid: env.claude_pid(),
    };
    let mut said = |_: &str, format: &str| reads.iter().position(|r| *r == format).and_then(|i| answers.get(i).cloned());
    let mut r = run(ev, &cx, plugins, &switches, &mut said);
    let back = cx.pane.and_then(|_| {
        r.state.iter().find_map(|s| match s {
            crate::panestate::Req::Ended(crate::panestate::End::Back(d), _) => Some(d.clone()),
            _ => None,
        })
    });
    let relay = cx.pane.is_some()
        && r.state
            .iter()
            .any(|s| matches!(s, crate::panestate::Req::Relayed { view: true, .. }))
        && !crate::poll::no_autostart();
    // a turn's edge, about two a turn, and not the tool calls between (#2711)
    let edge = r.state.iter().any(|s| {
        use crate::panestate::Req;
        matches!(s, Req::Prompt | Req::Stopped | Req::Held(..) | Req::Off(_))
    });
    let (mut wake, mut unmade) = (None, Vec::new());
    if let Some(root) = &root {
        // the states sent each in a call of its own, after the first (crate::panestate::send_with)
        let lone = cx.pane.map_or(0, |_| r.state.iter().filter(|s| alone(s)).count());
        let call = Call {
            ev,
            pane: env.pane(),
            now,
            cut,
            us: trace::micros(start.elapsed()),
            tmux_calls: tmux_calls
                .saturating_add(u32::from(cx.pane.is_some() && (!r.tmux.is_empty() || r.state.len() > lone)))
                .saturating_add(u32::try_from(lone).unwrap_or(u32::MAX))
                .saturating_add(2 * u32::from(back.as_deref().is_some_and(crate::data::workdir::settable)))
                .saturating_add(u32::from(relay))
                .saturating_add(r.calls),
        };
        r.ops.extend(trace::op(&call, &r.ran, mode));
        r.ops.extend(trace::sweep(ev, now));
        unmade = super::apply::apply(root, &r.ops);
        wake = r.wake.then(|| root.join("wake"));
    }
    // a state write that may not have landed (#2719) is said after the put back and the start
    let sent = cx.pane.map_or(Ok(()), |pane| {
        crate::panestate::send_with(pane, &r.tmux, r.state, Some(now), Some((env.own(), now))).and_then(|report| {
            back.as_deref()
                .map_or(Ok(()), |d| put_back(pane, d))
                .and_then(|()| if relay { start_poller(&env.own().config) } else { Ok(()) })
                .and_then(|()| report.map_or(Ok(()), Err))
        })
    });
    let poked = wake.map(|dir| crate::push::poke(&dir));
    // a woken poller's tick heals its dir's panes; with none woken, or a poke that failed, the hook heals them
    let refused = match &poked {
        Some(p) if edge && !matches!(p, Ok(n) if *n > 0) => crate::panestate::heal(),
        _ => Vec::new(),
    };
    let healed = if refused.is_empty() { Ok(()) } else { Err(refused.join("; ")) };
    // #2672: a start note lists the mail once the writes, a /clear's link among them, and the
    // pane's new id are in, and is its plugin's line
    let mut noted = Ok(());
    for (name, note) in &r.notes {
        let (line, listed) = crate::msg::start_note(note, now, env.msg());
        r.out.extend(line.map(|o| (*name, o)));
        if let Err(why) = listed {
            noted = Err(why);
        }
    }
    let printed = match r.out.as_slice() {
        [] => Ok(()),
        [(_, line)] => writeln!(out, "{line}")
            .and_then(|()| out.flush())
            .map_err(|e| format!("the hook's stdout took no write: {e}")),
        many => Err(format!(
            "{} each planned the hook's stdout, so none is printed",
            many.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(" and ")
        )),
    };
    let said = if r.said.is_empty() { Ok(()) } else { Err(r.said.join("; ")) };
    // a /clear's link no later event makes (#2676), said after the pane writes that save the new id
    let made = if unmade.is_empty() { Ok(()) } else { Err(unmade.join("; ")) };
    sent.and(made)
        .and(poked.map_or(Ok(()), |p| p.map(|_| ())))
        .and(healed)
        .and(noted)
        .and(printed)
        .and(said)
        .map_err(crate::data::Fault::from)
}

/// The agent view's poller start after a relay (#174, #2112): the hook's config dir's, or the
/// default dir's for none and for one the own part cannot record, as that pane is polled on the
/// default dir (#685). A read of its slot or its dir option that fails, or no board to run, is the
/// verb's error, and the state written before it stays. Its words are the start's, after the
/// poller's name: a run-shell tmux did not answer may still start it (#2695).
fn start_poller(config: &crate::panestate::Config) -> Result<(), String> {
    let dir = match config {
        crate::panestate::Config::Dir(d) => Some(d.as_str()),
        _ => None,
    };
    crate::poll::ensure_one(dir).map_err(|e| format!("the agent view's poller: {e}"))
}

/// A SessionEnd's folder put back (#323, #2118), after the call that dropped the session's: `dir`,
/// the record's, taken by the writers' folder rule ([`crate::data::workdir::settable`]), through
/// [`crate::data::set_workdir`], its read and its write. A folder the rule refuses, or a read or a
/// write tmux refuses, is the verb's error, and the folder stays unset. A write tmux did not answer
/// is the verb's error too, said as the pane's folder's, as it may still land (#2695).
fn put_back(pane: &str, dir: &str) -> Result<(), String> {
    let not = "so the folder set before the session is not back";
    if !crate::data::workdir::settable(dir) {
        return Err(format!(
            "{dir:?} is not an absolute path to a folder, or holds a control character, {not}"
        ));
    }
    crate::data::set_workdir(pane, dir).map_err(|e| match e {
        crate::data::WriteError::Late(_) => format!("the pane's folder: {e}"),
        e => format!("{e}, {not}"),
    })
}

/// What the one read gives ([`settings`]): the trace's mode, each plugin's switch, in plugin
/// order, `@cockpit_rewake_cap`'s value as tmux holds it, and the answer to each pane read.
struct Settings {
    mode: Mode,
    switches: Vec<Switch>,
    cap: String,
    answers: Vec<String>,
}

/// The trace's mode, each of `plugins`' switches, in their order, `@cockpit_rewake_cap`'s value and
/// the answer to each of `reads` on `pane`, as `read` answers for the options it is handed,
/// `@cockpit_trace`, then each plugin's ([`super::plugin::option`]), then the cap
/// ([`super::review::REWAKE_CAP`]), and for those reads. Each is the global option, so a value set
/// on a session, a window or the pane is not read, as review-gate's `show-option -g` read none
/// (#2112). In the binary `read` is [`crate::data::options_and_reads`], one tmux call (#2112), made
/// again when tmux cut its answer (#2704), and its failure is in that function's words. With the
/// settings comes how many tmux calls `read` made (#2699). A value that names no mode or no switch
/// is an error, and then no plugin runs (ruling 7 on #2119). The cap's value is review-gate's to
/// read.
#[allow(clippy::type_complexity)]
fn settings(
    plugins: &[&dyn Plugin],
    pane: Option<&str>,
    reads: &[&str],
    read: impl FnOnce(&[&str], Option<&str>, &[&str]) -> Result<(Vec<String>, Vec<String>, u32), crate::data::Fault>,
) -> Result<(Settings, u32), crate::data::Fault> {
    let options: Vec<String> = plugins.iter().map(|p| super::plugin::option(p.name())).collect();
    let mut names = vec![trace::OPTION];
    names.extend(options.iter().map(String::as_str));
    names.push(super::review::REWAKE_CAP);
    let (said, answers, calls) = read(&names, pane, reads)?;
    let mode = trace::named(&said[0])?;
    let switches = plugins.iter().zip(&said[1..]).map(|(p, v)| super::plugin::switch(p.name(), v));
    let s = Settings {
        mode,
        switches: switches.collect::<Result<_, _>>()?,
        cap: said[names.len() - 1].clone(),
        answers,
    };
    Ok((s, calls))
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
    use std::io::sink;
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
            us: 1_793_700_000_250_000,
            pane: None,
            config: None,
            said: None,
            tmux_review: None,
            root: None,
            tmux: None,
            rewake_cap: "",
            sets: false,
            faulted: false,
            claude_pid: None,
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
            kept: kept.iter().copied().map(Scope::Files).collect(),
            dropped: vec![],
            fault: None,
            switch: Switch::On,
        }
    }

    /// What the one read answers: a value for each option, an answer for each pane read, and the
    /// tmux calls it made.
    type Said = Result<(Vec<String>, Vec<String>, u32), crate::data::Fault>;

    /// The read of a call out of a tmux pane, which makes none.
    fn unread(_: &[&str], _: Option<&str>, _: &[&str]) -> Said {
        unreachable!("a call out of a tmux pane reads no mode")
    }

    /// A read that answers `said`, one value for each option it is handed, the trace's first, then
    /// an unset `@cockpit_rewake_cap`, the last, and is asked for no pane read, as no test plugin
    /// names one.
    fn says<'a>(said: &'a [&'a str]) -> impl FnOnce(&[&str], Option<&str>, &[&str]) -> Said + 'a {
        move |names, _, reads| {
            assert_eq!(names.len(), said.len() + 1, "{names:?}");
            assert_eq!(names.last(), Some(&"@cockpit_rewake_cap"), "{names:?}");
            assert!(reads.is_empty(), "{reads:?}");
            Ok((said.iter().map(|s| s.to_string()).chain([String::new()]).collect(), Vec::new(), 1))
        }
    }

    /// `plugins` through [`sub`] on a SubagentStart of the session [`SESSION`], a UUID, with the
    /// state folder `dir`, out of a tmux pane, and no stdout.
    fn subbed(dir: &Path, plugins: &[&dyn Plugin]) -> Result<(), String> {
        subbed_to(dir, plugins, &mut sink())
    }

    /// [`subbed`] with the hook's stdout `out`.
    fn subbed_to(dir: &Path, plugins: &[&dyn Plugin], out: &mut dyn Write) -> Result<(), String> {
        let p = format!(r#"{{"session_id":"{SESSION}"}}"#);
        let ev = read(Verb::SubStart, p.as_bytes()).expect("the payload types");
        let env = Env::state_home(dir.to_str().expect("a utf-8 temp dir"));
        sub(&env, &ev, plugins, Instant::now(), false, false, unread, out).map_err(|f| f.why)
    }

    /// [`subbed`] in the tmux pane %5, with the trace's mode and the switches `opts` gives.
    fn paned(dir: &Path, plugins: &[&dyn Plugin], opts: impl FnOnce(&[&str], Option<&str>, &[&str]) -> Said) -> Result<(), String> {
        let p = format!(r#"{{"session_id":"{SESSION}"}}"#);
        let ev = read(Verb::SubStart, p.as_bytes()).expect("the payload types");
        let env = Env::in_pane_of(dir.to_str().expect("a utf-8 temp dir"), "%5");
        sub(&env, &ev, plugins, Instant::now(), false, false, opts, &mut sink()).map_err(|f| f.why)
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
        assert_eq!(ops(Verb::PostTool, &tool("TaskStop"), &[&p]).0, vec![op(Dir::Subs, "a")]);
        assert_eq!(ops(Verb::PostTool, &tool("Bash"), &[&p]).0, vec![]);
        assert_eq!(ops(Verb::PostTool, S1, &[&p]).0, vec![], "no tool");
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
            kept: vec![Scope::Files(Dir::Subs)],
            dropped: vec![Scope::Files(Dir::Accounts)],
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
    /// goes with its log, and no fault. pane-state holds SessionEnd's grant too (#2112), and out of a
    /// tmux pane plans nothing.
    #[test]
    fn subagent_log_drops_a_sessions_files_and_list_at_session_end() {
        let (got, ran) = ops(Verb::SubEnd, S1, crate::hook::plugins::ALL);
        assert_eq!(
            ran,
            vec![clean("subagent-log", &[Dir::Subs, Dir::Writes]), clean("pane-state", &[])]
        );
        let list = Op::Remove {
            dir: Dir::Writes,
            names: vec!["s1".into()],
        };
        assert!(got.contains(&list), "{got:?}");
    }

    /// subs::taskstop reads no tool name since #2119. The PostToolUse grant's matcher runs
    /// subagent-log for TaskStop alone, so another tool's payload of that shape writes nothing.
    /// pane-state holds PostToolUse's grant too (#2112), and out of a tmux pane plans nothing.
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
            ops(Verb::PostTool, &stop("TaskStop"), crate::hook::plugins::ALL),
            (vec![kill], vec![clean("subagent-log", &[Dir::Subs]), clean("pane-state", &[])])
        );
        assert_eq!(
            ops(Verb::PostTool, &stop("Bash"), crate::hook::plugins::ALL),
            (vec![], vec![clean("pane-state", &[])])
        );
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
            dropped: vec![Scope::Files(Dir::Writes), Scope::Files(Dir::Accounts)],
            ..clean("two", &[Dir::Subs])
        };
        assert_eq!(ran, vec![record]);
        let f = fixture("dispatch-two");
        assert_eq!(subbed(&f.0, &[&P("two", START, two)]), Ok(()));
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
        assert_eq!(paned(&f.0, &[&P("next", START, a)], |_, _, _| Err(why.clone().into())), Err(why));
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

    /// #2112: the one read's `@cockpit_rewake_cap` and whether the walk faulted reach each plugin's
    /// context, with the hook's root, TMUX and whether its grant keeps pane writes, false for an
    /// observed one. The calls a plugin made itself are counted in the line's `tmux_calls`.
    #[test]
    fn a_plugins_context_holds_the_cap_and_the_fault_and_its_own_calls_are_counted() {
        /// What one plugin call saw: the cap, the fault, whether pane writes are kept, a root, TMUX.
        type Seen = (String, bool, bool, bool, Option<String>);
        static SEEN: std::sync::Mutex<Vec<Seen>> = std::sync::Mutex::new(Vec::new());
        struct Sees;
        impl Plugin for Sees {
            fn name(&self) -> &'static str {
                "sees"
            }

            fn grants(&self) -> &'static [Grant] {
                PANE_SUBS
            }

            fn on(&self, _: &HookEvent, cx: &Ctx) -> Result<Effects, ()> {
                let seen = (
                    cx.rewake_cap.to_string(),
                    cx.faulted,
                    cx.sets,
                    cx.root.is_some(),
                    cx.tmux.map(String::from),
                );
                SEEN.lock().expect("unpoisoned").push(seen);
                Ok(Effects {
                    calls: 1,
                    ..Effects::default()
                })
            }
        }
        let f = fixture("dispatch-cap");
        let p = format!(r#"{{"session_id":"{SESSION}"}}"#);
        let ev = read(Verb::SubStart, p.as_bytes()).expect("the payload types");
        let env = Env::in_pane_of(f.0.to_str().expect("a utf-8 temp dir"), "%5");
        let opts = |names: &[&str], _: Option<&str>, _: &[&str]| -> Said {
            let mut said = vec![String::new(); names.len()];
            said[0] = "on".into();
            said[names.len() - 1] = "7".into();
            Ok((said, Vec::new(), 1))
        };
        assert_eq!(sub(&env, &ev, &[&Sees], Instant::now(), false, true, opts, &mut sink()), Ok(()));
        let tmux = Some("/zz/default,1,0".to_string());
        assert_eq!(
            SEEN.lock().expect("unpoisoned").as_slice(),
            [("7".to_string(), true, true, true, tmux.clone())]
        );
        assert_eq!(
            line_in(&f.0.join("tmux-cockpit"))["tmux_calls"],
            json!(2),
            "the read and the plugin's own call"
        );
        let observe = |names: &[&str], _: Option<&str>, _: &[&str]| -> Said {
            let mut said = vec![String::new(); names.len()];
            said[1] = "observe".into();
            Ok((said, Vec::new(), 1))
        };
        let f = fixture("dispatch-cap-observed");
        let env = Env::in_pane_of(f.0.to_str().expect("a utf-8 temp dir"), "%5");
        assert_eq!(sub(&env, &ev, &[&Sees], Instant::now(), false, false, observe, &mut sink()), Ok(()));
        assert_eq!(SEEN.lock().expect("unpoisoned")[1], (String::new(), false, false, true, tmux));
    }

    /// #2112: a clock before 1970 is the verb's error, as no trace line can name it. A clock after
    /// 1970 gives its second.
    #[test]
    fn a_clock_before_1970_is_the_verbs_error() {
        use crate::hook::now;
        use std::time::Duration;
        assert_eq!(now(Some(Duration::from_secs(5))), Ok(Duration::from_secs(5)));
        assert_eq!(now(None), Err("the clock is before 1970, so the hook writes nothing".to_string()));
    }

    /// #2119, #2112: the one read asks for `@cockpit_trace`, then each plugin's switch, in plugin
    /// order, then `@cockpit_rewake_cap`.
    #[test]
    fn the_read_names_the_trace_and_each_plugins_switch_in_order() {
        let f = fixture("dispatch-switch-names");
        let mut asked = Vec::new();
        let opts = |names: &[&str], _: Option<&str>, _: &[&str]| -> Said {
            asked = names.iter().map(|n| n.to_string()).collect();
            Ok((vec![String::new(); names.len()], Vec::new(), 1))
        };
        assert_eq!(paned(&f.0, &[&P("first", START, a), &P("second", START, b)], opts), Ok(()));
        assert_eq!(
            asked,
            [
                "@cockpit_trace",
                "@cockpit_plugin_first",
                "@cockpit_plugin_second",
                "@cockpit_rewake_cap"
            ]
        );
    }

    /// #2112: a pane read of a plugin that holds a grant for the event rides in the one read, asked
    /// for the call's pane with its format, and its answer is that plugin's `said`.
    #[test]
    fn a_pane_read_rides_in_the_one_read_and_its_answer_is_the_plugins() {
        static GOT: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
        struct Reads;
        impl Plugin for Reads {
            fn name(&self) -> &'static str {
                "reads"
            }

            fn grants(&self) -> &'static [Grant] {
                START
            }

            fn reads(&self, _: Event) -> Option<&'static str> {
                Some("#{pane_id}x")
            }

            fn on(&self, _: &HookEvent, cx: &Ctx) -> Result<Effects, ()> {
                *GOT.lock().expect("unpoisoned") = cx.said.map(String::from);
                Ok(Effects::default())
            }
        }
        let f = fixture("dispatch-joined-read");
        let mut asked = (None, Vec::new());
        let opts = |names: &[&str], pane: Option<&str>, reads: &[&str]| -> Said {
            asked = (pane.map(String::from), reads.iter().map(|r| r.to_string()).collect::<Vec<_>>());
            Ok((vec![String::new(); names.len()], vec!["%5\u{1f}y\n".into()], 1))
        };
        assert_eq!(paned(&f.0, &[&Reads, &P("next", START, a)], opts), Ok(()));
        assert_eq!(asked, (Some("%5".to_string()), vec!["#{pane_id}x".to_string()]));
        assert_eq!(GOT.lock().expect("unpoisoned").as_deref(), Some("%5\u{1f}y\n"));
    }

    /// #2112, Q11 of the S2 plan: a call with no state folder still reads the mode and the switches
    /// in a pane and runs the plugins, as a pane write needs no folder. It writes no file.
    #[test]
    fn a_call_with_no_state_folder_reads_the_mode_and_writes_no_file() {
        let p = format!(r#"{{"session_id":"{SESSION}"}}"#);
        let ev = read(Verb::SubStart, p.as_bytes()).expect("the payload types");
        let env = Env::in_pane_of("rel", "%5");
        let mut asked = Vec::new();
        let opts = |names: &[&str], _: Option<&str>, _: &[&str]| -> Said {
            asked = names.iter().map(|n| n.to_string()).collect();
            Ok((vec![String::new(); names.len()], Vec::new(), 1))
        };
        assert_eq!(
            sub(&env, &ev, &[&P("next", START, a)], Instant::now(), false, false, opts, &mut sink()),
            Ok(())
        );
        assert_eq!(asked, ["@cockpit_trace", "@cockpit_plugin_next", "@cockpit_rewake_cap"]);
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
        assert_eq!(
            sub(&env, &end, &[], Instant::now(), false, false, says(&["off"]), &mut sink()),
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
            kept: kept.to_vec(),
            dropped: dropped.to_vec(),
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

    fn sets_and_says() -> Result<Effects, ()> {
        Ok(Effects {
            say: Some("why".into()),
            ..sets()?
        })
    }

    fn says_alone() -> Result<Effects, ()> {
        Ok(Effects {
            say: Some("why".into()),
            ..Effects::default()
        })
    }

    /// #2112: what a plugin says is kept under a grant of the pane's options, with pane writes or
    /// with none planned, and dropped under a grant of folders alone or when observed.
    #[test]
    fn what_a_plugin_says_is_kept_under_a_grant_of_the_panes_options() {
        let ev = read(Verb::SubStart, S1.as_bytes()).expect("the payload types");
        for fx in [sets_and_says as fn() -> Result<Effects, ()>, says_alone] {
            let said = |g: &'static [Grant], s: Switch| run(&ev, &at(), &[&P("says", g, fx)], &[s], &mut unasked).said;
            assert_eq!(said(PANE, Switch::On), ["why"]);
            assert!(said(START, Switch::On).is_empty());
            assert!(said(PANE, Switch::Observe).is_empty());
        }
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
    /// CwdChanged, `pre-tool` and the other sub verbs do not run it.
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
        let (pre, post) = (named("PreToolUse"), named("PostToolUse"));
        let subs = [Verb::SubStart, Verb::SubStop, Verb::SubIdle, Verb::SubEnd];
        let tools = [(Verb::PreTool, pre.as_str()), (Verb::PostTool, post.as_str())];
        for (verb, p) in [(Verb::Session, cwd.as_str())]
            .into_iter()
            .chain(tools)
            .chain(subs.map(|v| (v, S1)))
        {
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

    /// A grant of a state on SubagentStart, the pane, its sums and the board, and one without the
    /// sums.
    static STATES: &[Grant] = &[Grant {
        event: Event::SubagentStart,
        matcher: None,
        caps: &[Cap::State(Scope::PaneOpts), Cap::State(Scope::FleetOpts), Cap::State(Scope::Board)],
    }];
    static NO_FLEET: &[Grant] = &[Grant {
        event: Event::SubagentStart,
        matcher: None,
        caps: &[Cap::State(Scope::PaneOpts), Cap::State(Scope::Board)],
    }];

    fn wakes_pane() -> Result<Effects, ()> {
        Ok(Effects {
            state: Some(crate::panestate::Req::Wake),
            ..Effects::default()
        })
    }

    fn runs_pane() -> Result<Effects, ()> {
        Ok(Effects {
            state: Some(crate::panestate::Req::Running),
            ..Effects::default()
        })
    }

    /// A SubagentStart through `plugins` with each one's `switch`, in the pane `pane`: the states
    /// kept, and the records with each `on`'s time set to 0.
    fn stated(plugins: &[&dyn Plugin], switches: &[Switch], pane: Option<&'static str>) -> (Vec<crate::panestate::Req>, Vec<Ran>) {
        let ev = read(Verb::SubStart, S1.as_bytes()).expect("the payload types");
        let r = run(&ev, &Ctx { pane, ..at() }, plugins, switches, &mut unasked);
        (r.state, r.ran.into_iter().map(|r| Ran { us: 0, ..r }).collect())
    }

    const WHOLE: &[Scope] = &[Scope::PaneOpts, Scope::FleetOpts, Scope::Board];

    /// #2112: a state under a grant of the pane, its sums and the board is the dispatch's state,
    /// and the record keeps pane, fleet and board, in that order.
    #[test]
    fn a_state_under_a_whole_grant_is_kept_and_named_pane_fleet_board() {
        let p = P("state", STATES, wakes_pane);
        assert_eq!(
            stated(&[&p], &[Switch::On], Some("%5")),
            (vec![crate::panestate::Req::Wake], vec![rec("state", WHOLE, &[])])
        );
    }

    /// #2112: a state is kept whole or dropped whole. One under a grant without the sums, one an
    /// observed plugin plans, and one with no pane to write on are each dropped and named pane,
    /// fleet and board.
    #[test]
    fn a_state_without_the_sums_an_observer_or_a_pane_is_dropped_whole_and_named() {
        let (part, whole) = (P("state", NO_FLEET, wakes_pane), P("state", STATES, wakes_pane));
        assert_eq!(
            stated(&[&part], &[Switch::On], Some("%5")),
            (vec![], vec![rec("state", &[], WHOLE)])
        );
        let observed = Ran {
            switch: Switch::Observe,
            ..rec("state", &[], WHOLE)
        };
        assert_eq!(stated(&[&whole], &[Switch::Observe], Some("%5")), (vec![], vec![observed]));
        assert_eq!(stated(&[&whole], &[Switch::On], None), (vec![], vec![rec("state", &[], WHOLE)]));
    }

    /// #2112: two states in one dispatch are both kept, each its plugin's, in plugin order, and the
    /// dispatch sends them in that order, a state sent alone, the recount, in a call of its own after
    /// the first.
    #[test]
    fn two_states_in_one_dispatch_are_both_kept_in_plugin_order() {
        use crate::panestate::Req;
        let (first, second) = (P("first", STATES, wakes_pane), P("second", STATES, runs_pane));
        let both = vec![rec("first", WHOLE, &[]), rec("second", WHOLE, &[])];
        let on = [Switch::On, Switch::On];
        assert_eq!(stated(&[&first, &second], &on, Some("%5")), (vec![Req::Wake, Req::Running], both));
        let flipped = vec![rec("second", WHOLE, &[]), rec("first", WHOLE, &[])];
        assert_eq!(
            stated(&[&second, &first], &on, Some("%5")),
            (vec![Req::Running, Req::Wake], flipped)
        );
    }

    /// A grant of subs/ and the pane's options on SubagentStart.
    static PANE_SUBS: &[Grant] = &[Grant {
        event: Event::SubagentStart,
        matcher: None,
        caps: &[Cap::State(Scope::Files(Dir::Subs)), Cap::State(Scope::PaneOpts)],
    }];

    fn outs_alone() -> Result<Effects, ()> {
        Ok(Effects {
            out: Some(json!({"a": 1})),
            ..Effects::default()
        })
    }

    fn sets_and_outs() -> Result<Effects, ()> {
        Ok(Effects {
            out: Some(json!({"a": 1})),
            ..sets()?
        })
    }

    fn writes_and_outs() -> Result<Effects, ()> {
        Ok(Effects {
            out: Some(json!({"a": 1})),
            ..a()?
        })
    }

    /// A stdout that checks, at its first write, that the call's file is written and the board's
    /// FIFO poked, then keeps what it is handed.
    struct After {
        log: std::path::PathBuf,
        fifo: std::fs::File,
        checked: bool,
        got: Vec<u8>,
    }

    impl Write for After {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            use std::io::Read;
            if !self.checked {
                assert!(self.log.exists(), "the file is written before the print");
                let mut byte = [0u8; 8];
                assert_eq!(self.fifo.read(&mut byte).expect("a byte"), 1, "the poke is made before the print");
                self.checked = true;
            }
            self.got.extend_from_slice(b);
            Ok(b.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// #2112: a plugin's stdout line is printed once, after the files are written and the board's
    /// FIFOs poked.
    #[test]
    fn a_plugins_out_is_printed_once_after_the_writes_and_the_poke() {
        let f = fixture("dispatch-out");
        let dir = f.0.join("tmux-cockpit/wake");
        own(&f.0.join("tmux-cockpit"));
        own(&dir);
        let mut out = After {
            log: f.0.join("tmux-cockpit/subs/s1.log"),
            fifo: fifo(&dir.join("1.0")),
            checked: false,
            got: Vec::new(),
        };
        let got = subbed_to(&f.0, &[&P("outs", PANE_SUBS, writes_and_outs), &P("wakes", WAKES, wake)], &mut out);
        assert_eq!(got, Ok(()));
        assert!(out.checked);
        assert_eq!(out.got, b"{\"a\":1}\n");
    }

    /// #2112: a plugin's stdout line is kept under a grant of the pane's options, with pane writes
    /// or with none planned, and dropped under a grant of folders alone or when observed.
    #[test]
    fn an_out_is_kept_under_a_grant_of_the_panes_options_and_dropped_under_observe_or_one_without() {
        let ev = read(Verb::SubStart, S1.as_bytes()).expect("the payload types");
        for fx in [outs_alone as fn() -> Result<Effects, ()>, sets_and_outs] {
            let out = |g: &'static [Grant], s: Switch| run(&ev, &at(), &[&P("outs", g, fx)], &[s], &mut unasked).out;
            assert_eq!(out(PANE, Switch::On), [("outs", json!({"a": 1}))]);
            assert!(out(START, Switch::On).is_empty());
            assert!(out(PANE, Switch::Observe).is_empty());
        }
    }

    /// #2112: a kept stdout line is printed though the poke fails, and the poke's words are the
    /// verb's error.
    #[test]
    fn a_kept_out_is_printed_though_the_poke_fails() {
        let f = fixture("dispatch-out-poke");
        let root = f.0.join("tmux-cockpit");
        own(&root);
        std::fs::write(root.join("wake"), "").expect("a file where the folder goes");
        let mut out = Vec::new();
        let got = subbed_to(&f.0, &[&P("outs", PANE, outs_alone), &P("wakes", WAKES, wake)], &mut out);
        let why = got.expect_err("the poke fails");
        assert!(why.starts_with(&format!("cannot read {}: ", root.join("wake").display())), "{why}");
        assert_eq!(out, b"{\"a\":1}\n");
    }

    /// #2112: Claude Code reads one JSON object, so lines from two plugins are the verb's error,
    /// with both names, and neither is printed.
    #[test]
    fn two_outs_are_the_verbs_error_and_none_is_printed() {
        let f = fixture("dispatch-two-outs");
        let mut out = Vec::new();
        let got = subbed_to(&f.0, &[&P("a", PANE, outs_alone), &P("b", PANE, outs_alone)], &mut out);
        assert_eq!(got, Err("a and b each planned the hook's stdout, so none is printed".into()));
        assert!(out.is_empty(), "{out:?}");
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

    /// #2112: a stdout that takes no write is the verb's error.
    #[test]
    fn an_out_the_stdout_refuses_is_the_verbs_error() {
        let f = fixture("dispatch-out-closed");
        let got = subbed_to(&f.0, &[&P("outs", PANE, outs_alone)], &mut Closed);
        let why = got.expect_err("the write fails");
        assert!(why.starts_with("the hook's stdout took no write: "), "{why}");
    }

    fn outs_controls() -> Result<Effects, ()> {
        Ok(Effects {
            out: Some(json!({"t": "a\nb\u{1b}c"})),
            ..Effects::default()
        })
    }

    /// #2112: a stdout line is one line of JSON, its newline and control characters escaped.
    #[test]
    fn an_out_is_one_line_of_json() {
        let f = fixture("dispatch-out-line");
        let mut out = Vec::new();
        assert_eq!(subbed_to(&f.0, &[&P("outs", PANE, outs_controls)], &mut out), Ok(()));
        let text = String::from_utf8(out).expect("utf-8");
        assert_eq!(text.matches('\n').count(), 1, "{text:?}");
        assert!(text.ends_with('\n'), "{text:?}");
        let back: Value = serde_json::from_str(&text).expect("the line is JSON");
        assert_eq!(back, json!({"t": "a\nb\u{1b}c"}));
    }
}
