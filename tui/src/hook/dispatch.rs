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
    crate::data::set_workdir(pane, dir).map_err(|e| e.named_as("the pane's folder", |e| format!("{e}, {not}")))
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

    fn spills() -> Result<Effects, ()> {
        fx(vec![op(Dir::Subs, "a\n"), op(Dir::Accounts, "x\n")])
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

    /// A FIFO at `p`, opened for reading without waiting for a writer, as the poller holds one.
    fn fifo(p: &Path) -> std::fs::File {
        use std::os::unix::fs::OpenOptionsExt;
        let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).expect("no NUL in a temp path");
        // SAFETY: mkfifo on a NUL-terminated path this test owns.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0, "{p:?}");
        let mut o = std::fs::OpenOptions::new();
        o.read(true).custom_flags(libc::O_NONBLOCK).open(p).expect("the FIFO opens")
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

    fn outs_controls() -> Result<Effects, ()> {
        Ok(Effects {
            out: Some(json!({"t": "a\nb\u{1b}c"})),
            ..Effects::default()
        })
    }
}
