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
/// dropped), and so the start note and the reminder each of them plans (#2672, #3064), the tmux calls the plugins made
/// themselves ([`super::plugin::Effects::calls`]), whether the kept pane writes take an agent's
/// name off ([`super::plugin::Effects::unnamed`]), the wait a grant kept (#1507), and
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
    pub reminders: Vec<(&'static str, crate::msg::Reminder)>,
    pub calls: u32,
    pub unnamed: bool,
    pub fill: Option<crate::name::Fill>,
    pub retitle: Option<crate::name::Retitle>,
    pub wait: Option<crate::ask::answer::Wait>,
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
                    run.unnamed |= fx.unnamed;
                    run.tmux.extend(fx.tmux);
                }
                if g.sets() {
                    run.said.extend(fx.say);
                    run.out.extend(fx.out.map(|o| (p.name(), o)));
                    run.notes.extend(fx.note.map(|n| (p.name(), n)));
                    run.reminders.extend(fx.remind.map(|n| (p.name(), n)));
                    run.fill = run.fill.or(fx.fill);
                    run.retitle = run.retitle.or(fx.retitle);
                }
                if g.decides() {
                    run.wait = fx.wait;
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
/// poller for the hook's config dir starts ([`crate::poll::ensure_one`], #174). At the end of the
/// main thread's turn, with auto mode's options set, its start comes after the states, in a call of
/// its own, also after a state write that tmux did not answer in time
/// ([`crate::panestate::auto_start`], #2955). A call tmux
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
/// ([`crate::msg::start_note`], #2672). A write
/// that fails, or lines from two plugins, is the verb's error, and then nothing is printed. Last of
/// all, with no error so far, the wait a grant kept runs, and the decision it gives is printed
/// ([`crate::ask::answer::Wait::run`], #1507): the pane's state and the trace line are in before it. `start` is
/// when the call began, before its payload read, and `cut` is whether that read stopped at its
/// bound. `faulted` is whether the walk to the claude above the hook faulted, which the plugins'
/// [`Ctx`] carries (#1992, #2112). The one read also gives `@cockpit_rewake_cap`'s global value
/// to each plugin's [`Ctx`] ([`super::review::REWAKE_CAP`]). The line's `tmux_calls` counts each
/// try of the read, made again when tmux cut its answer ([`crate::data::reread`], #2699), the one
/// call of the pane writes and the states, each state sent alone, a put back's read and write, auto
/// mode's start, once however often it is asked again, the poller start's read of its slot, which
/// it is written before, and the calls a plugin made itself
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
            auto: None,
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
        socket: env.socket(),
        code_mode: env.code_mode(),
    };
    let mut said = |_: &str, format: &str| reads.iter().position(|r| *r == format).and_then(|i| answers.get(i).cloned());
    let mut r = run(ev, &cx, plugins, &switches, &mut said);
    let back = cx.pane.and_then(|_| {
        r.state.iter().find_map(|s| match s {
            crate::panestate::Req::Ended(crate::panestate::End::Back(d), ..) => Some(d.clone()),
            _ => None,
        })
    });
    // an agent's name goes at its claude's end and at another one's start, and so its window's (#3064)
    let gone = cx.pane.filter(|_| {
        use crate::panestate::{End, Req};
        r.unnamed || r.state.iter().any(|s| matches!(s, Req::Ended(e, ..) if *e != End::Keep))
    });
    let relay = cx.pane.is_some()
        && r.state
            .iter()
            .any(|s| matches!(s, crate::panestate::Req::Relayed { view: true, .. }))
        && !crate::poll::no_autostart();
    // a turn's edge, about two a turn, and not the tool calls between (#2711)
    let edge = r.state.iter().any(|s| {
        use crate::panestate::Req;
        matches!(s, Req::Prompt(..) | Req::Stopped(_) | Req::Behind(..) | Req::Off(_))
    });
    // auto mode at the end of the main thread's turn, with whether it failed on its rate limit (#1604)
    let ended = s.auto.zip(r.state.iter().find_map(|s| match s {
        crate::panestate::Req::Stopped(_) => Some(false),
        crate::panestate::Req::Failed(limit) => Some(*limit),
        _ => None,
    }));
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
                .saturating_add(u32::from(gone.is_some()))
                .saturating_add(u32::from(relay))
                .saturating_add(u32::from(cx.pane.is_some() && ended.is_some()))
                .saturating_add(r.calls),
        };
        r.ops.extend(trace::op(&call, &r.ran, mode));
        r.ops.extend(trace::sweep(ev, now));
        unmade = super::apply::apply(root, &r.ops);
        wake = r.wake.then(|| root.join("wake"));
    }
    // a state write that may not have landed (#2719) is said after the put back and the start
    let mut unstarted = Ok(());
    let sent = cx.pane.map_or(Ok(()), |pane| {
        use crate::data::WriteError;
        use crate::panestate::{auto_start, send_with};
        let start = || ended.map_or(Ok(()), |(cmd, limit)| auto_start(&cmd, pane, limit));
        match send_with(pane, &r.tmux, r.state, Some(now), Some((env.own(), now))) {
            Ok(report) => back
                .as_deref()
                .map_or(Ok(()), |d| put_back(pane, d))
                .and_then(|()| if relay { start_poller(&env.own().config) } else { Ok(()) })
                .and_then(|()| {
                    unstarted = start();
                    report.map_or(Ok(()), Err)
                }),
            // the write may still land, and then the turn is over
            Err(e @ WriteError::Late(_)) => {
                unstarted = start();
                Err(e.to_string())
            }
            Err(e) => Err(e.to_string()),
        }
    });
    if let Some(pane) = gone {
        crate::name::window_looks(pane);
    }
    let poked = wake.map(|dir| crate::push::poke(&dir));
    // a woken poller's tick heals its dir's panes; with none woken, or a poke that failed, the hook heals them
    let refused = match &poked {
        Some(p) if edge && !matches!(p, Ok(n) if *n > 0) => crate::panestate::heal(),
        _ => Vec::new(),
    };
    let healed = if refused.is_empty() { Ok(()) } else { Err(refused.join("; ")) };
    // #2672: a start note compares the pane's name once the writes are in, and is its plugin's line
    let mut noted = Ok(());
    for (name, note) in &r.notes {
        let (line, listed) = crate::msg::start_note(note, now);
        r.out.extend(line.map(|o| (*name, o)));
        if let Err(why) = listed {
            noted = Err(why);
        }
    }
    for (name, reminder) in &r.reminders {
        match reminder.line(env.msg()) {
            Ok(line) => r.out.push((*name, line)),
            Err(why) => noted = Err(why),
        }
    }
    // #3151: a /rename names the pane, after the writes that take an old name off
    r.retitle = r.retitle.filter(|_| sent.is_ok());
    if let (Some(pane), Some(t)) = (cx.pane, r.retitle.as_mut()) {
        t.settle(pane);
    }
    // the pane's name for Claude Code, or why it did not get one from there, goes in the hook's one line
    if let Some(t) = r.retitle.as_ref().filter(|_| r.out.len() < 2) {
        let line = t.add(r.out.pop().map(|(_, line)| line), ev.body.event().name());
        r.out.extend(line.map(|l| ("session", l)));
    }
    let printed = match r.out.as_slice() {
        [] => Ok(()),
        [(_, line)] => print(out, line),
        many => Err(format!(
            "{} each planned the hook's stdout, so none is printed",
            many.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(" and ")
        )),
    };
    // #3064: only a reminder that went out is kept as said: a hook that ends before this says it again
    let told = match cx.pane {
        Some(pane) if printed.is_ok() && noted.is_ok() => r.reminders.iter().try_for_each(|(_, m)| m.told(pane)),
        _ => Ok(()),
    };
    let titled = match (cx.pane, &r.retitle) {
        (Some(pane), Some(t)) if printed.is_ok() => t.told(pane),
        _ => Ok(()),
    };
    // #3112: after the state and the hook's line, so a wait for the names holds up neither
    let filled = match (cx.pane, &r.fill) {
        (Some(pane), Some(fill)) if sent.is_ok() => fill.write(pane),
        _ => Ok(()),
    };
    // a /clear's link no later event makes (#2676), said after the pane writes that save the new id
    let made = if unmade.is_empty() { Ok(()) } else { Err(unmade.join("; ")) };
    let done = sent
        .and(made)
        .and(poked.map_or(Ok(()), |p| p.map(|_| ())))
        .and(healed)
        .and(printed)
        .and(told)
        .and(titled)
        .and(filled);
    // What the person must know in words of its own, one at most, as a message takes the place of the one
    // before: a review not handed over first. A fault beside it is in the log alone, or hook_run's general
    // line would hide it.
    if let Some(line) = r.said.first() {
        crate::data::say(line, true);
    } else if unstarted.is_err() {
        crate::data::say("auto mode may not have started. Look at the agent's account on the board", true);
    } else if let Err(why) = std::mem::replace(&mut noted, Ok(())) {
        crate::data::say_why("an agent may have missed a note from cockpit", &why);
    } else {
        // the ask's wait comes last, and only when nothing failed
        let waited = done.and_then(|()| match r.wait.map(crate::ask::answer::Wait::run).transpose()?.flatten() {
            Some(line) => print(out, &line).and_then(|()| plans_on(cx.pane, &line)),
            None => Ok(()),
        });
        return waited.map_err(crate::data::Fault::from);
    }
    for why in [done, unstarted, noted].into_iter().filter_map(Result::err) {
        crate::data::log(&why);
    }
    Ok(())
}

/// Running on `pane` once the board's no to a plan went out: Claude Code fires no hook for the refused call, and the agent plans
/// on. As its PostToolUse would, it ends that ask alone.
fn plans_on(pane: Option<&str>, said: &serde_json::Value) -> Result<(), String> {
    use crate::panestate::{Caller, Req, Task, send_with};
    let Some(pane) = pane.filter(|_| said["hookSpecificOutput"]["decision"]["behavior"] == "deny") else {
        return Ok(());
    };
    let ended = Req::PostTool(Caller::Main, format!("{}/", crate::ask::model::PLAN), Task::Same);
    let done = send_with(pane, &[], vec![ended], Some(crate::data::sessions::now()), None).map_err(|e| e.to_string())?;
    done.map_or(Ok(()), Err)
}

/// One line of Claude Code's hook JSON on the hook's stdout.
fn print(out: &mut dyn Write, line: &serde_json::Value) -> Result<(), String> {
    writeln!(out, "{line}")
        .and_then(|()| out.flush())
        .map_err(|e| format!("the hook's stdout took no write: {e}"))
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
/// order, `@cockpit_rewake_cap`'s value as tmux holds it, agent-state's command when auto mode may
/// be on ([`crate::panestate::auto_cmd`]), and the answer to each pane read.
struct Settings {
    mode: Mode,
    switches: Vec<Switch>,
    cap: String,
    auto: Option<String>,
    answers: Vec<String>,
}

/// The trace's mode, each of `plugins`' switches, in their order, `@cockpit_rewake_cap`'s value and
/// the answer to each of `reads` on `pane`, as `read` answers for the options it is handed,
/// `@cockpit_trace`, then each plugin's ([`super::plugin::option`]), then the cap
/// ([`super::review::REWAKE_CAP`]) and auto mode's two ([`crate::panestate::AUTO_OPTS`]), and for
/// those reads. Each is the global option, so a value set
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
    names.extend(crate::panestate::AUTO_OPTS);
    let (said, answers, calls) = read(&names, pane, reads)?;
    let mode = trace::named(&said[0])?;
    let switches = plugins.iter().zip(&said[1..]).map(|(p, v)| super::plugin::switch(p.name(), v));
    let s = Settings {
        mode,
        switches: switches.collect::<Result<_, _>>()?,
        cap: said[options.len() + 1].clone(),
        auto: crate::panestate::auto_cmd(&said[options.len() + 2..]).map(String::from),
        answers,
    };
    Ok((s, calls))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hook::Verb;
    use crate::hook::apply::tests::fixture;
    use crate::hook::event::{Event, read};
    use crate::hook::plugin::{Effects, Scope};
    use crate::hook::trace::tests::SESSION;
    use serde_json::{Value, json};
    use std::io::sink;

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

    /// What the one read answers: a value for each option, an answer for each pane read, and the
    /// tmux calls it made.
    type Said = Result<(Vec<String>, Vec<String>, u32), crate::data::Fault>;

    /// The read of a call out of a tmux pane, which makes none.
    fn unread(_: &[&str], _: Option<&str>, _: &[&str]) -> Said {
        unreachable!("a call out of a tmux pane reads no mode")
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

    const CHILD: &str = "hook::dispatch::tests::child";

    /// The child half of the row below, run by `crate::panics::tests::run`. With `PANICS_CHILD`
    /// unset it returns, so a plain run passes it. It installs the hook first, as main does.
    /// `caught:<dir>` runs `boom`, `resumes` and then `next` through [`subbed`] with the state
    /// folder `dir`, which the row made and removes, and checks that the verb is done and that the
    /// trace line holds both faults. Any other mode fails before the hook is in.
    #[test]
    fn child() {
        let Ok(how) = std::env::var("PANICS_CHILD") else {
            return;
        };
        let (mode, dir) = how.split_once(':').unwrap_or((how.as_str(), ""));
        assert_eq!(mode, "caught", "no child mode {how:?}");
        crate::panics::install();
        let (boom, next) = (P("boom", START, boom), P("next", START, a));
        let resumes = P("resumes", START, resumes);
        assert_eq!(subbed(Path::new(dir), &[&boom, &resumes, &next]), Ok(()));
        let at = BOOM_AT.get().expect("boom ran").to_string();
        let want = json!([
            {"name": "boom", "us": 0, "effects": [], "dropped": [], "fault": {"kind": "panic", "at": at}},
            {"name": "resumes", "us": 0, "effects": [], "dropped": [], "fault": {"kind": "panic"}},
            {"name": "next", "us": 0, "effects": ["subs"], "dropped": []}
        ]);
        assert_eq!(traced(&Path::new(dir).join("tmux-cockpit"))["plugins"], want);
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
}
