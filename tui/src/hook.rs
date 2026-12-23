//! The Claude Code hooks' verbs (epic #1618). `hook_run` in `scripts/lib/tui.sh`, the thin entry,
//! calls `cockpit-tui hook --abi <N> <verb>` with the hook's payload on stdin. The verbs so far
//! are agent-state's five `sub-*`, the subagent log's writers (#1621, [`subs`]), its `pre-tool`
//! and `post-tool`, PreToolUse's and PostToolUse's running (#2112), its `needs-input`,
//! PermissionRequest's ask and state (#2112), its `error`, PostToolUseFailure's running and
//! StopFailure's error (#2112), its `notify`, a Notification's needs-input or idle (#2112),
//! agent-context's `acct-note`,
//! which keeps each account's newest reading (#1603), the session's id, folder and transcript as
//! pane options: agent-state's `session` and, for Stop's id, `sub-reconcile` ([`session`], #1624),
//! and `launch`, which agent-state and agent-context run before they write on the pane (#1992,
//! #2091). `--abi` alone is what the config load asks.
//!
//! Every verb but `acct-note` first asks how the claude above the hook was started (`gate`): a
//! nested claude's hook does nothing and exits 4 (#1750, #1992). A walk that faults fails the verb,
//! and `sub-reconcile` still runs review-gate's concession and rewake cap first ([`edge`], #2112).
//!
//! The exit set is closed: 0, 1, 3 or 4, never 2. Claude Code reads a hook's exit 2 as a block on
//! PreToolUse, UserPromptSubmit and Stop (<https://code.claude.com/docs/en/hooks>, "Exit code 2
//! behavior per event"). `hook_run` drops this binary's stdout but sub-reconcile's, shows its
//! stderr's first line on an exit 1 (#1986), says nothing on an exit 4, and returns 0 on an exit 0
//! alone. Its callers exit 0 whatever it returns, and this side never offers it a 2. Nothing goes
//! to stdout but `--abi`'s number and the line a plugin plans ([`dispatch::sub`]).
//!
//! A verb runs in four steps: [`input`] reads the payload under its bounds, [`mod@env`] reads the
//! environment once, the writes are planned with no IO, and [`apply`] makes them, the only file
//! writes. A `sub-*` verb's payload, `pre-tool`'s, `post-tool`'s, `needs-input`'s and `notify`'s is typed for
//! its verb first ([`event`], #2119), and one that names another event fails there, before any
//! write. `session`'s and `error`'s payload is typed by the event it names, and one that names none
//! of its events fails the same way (#2112). The dispatcher ([`dispatch`]) then hands a sub verb's,
//! `pre-tool`'s, `post-tool`'s, `needs-input`'s, `notify`'s, `session`'s and `error`'s to each plugin that
//! holds a grant for its event ([`plugins`]) and keeps the writes and pane writes each grant
//! allows, unless a plugin's `@cockpit_plugin_<name>` turns it off or has it observe
//! ([`plugin::Switch`]). `sub-idle`'s TeammateIdle also runs the pane-state plugin, whose state the
//! dispatcher sends as one guarded tmux call on the pane (#2112). A call also appends one line to
//! the hook's `trace/` folder when `@cockpit_trace` asks for it ([`trace`]). A verb in a tmux pane
//! reads both with one tmux call. `acct-note`'s writes come from [`plan::note`], and its edge also
//! reads the file of the pane's account, after tmux names that account. The session plugin writes
//! tmux options, not files, by the rules [`session`] holds.
use crate::data::{Fault, Kind, Launch, acts, options_and_reads};
use std::io::Write;
use std::time::{Duration, Instant, SystemTime};

mod apply;
mod dispatch;
mod env;
mod event;
mod input;
mod plan;
mod plugin;
mod plugins;
mod review;
mod session;
pub mod subs;
mod trace;

pub(crate) use review::queued;

/// The hook ABI: the number the thin entries and this binary agree on. `HOOK_ABI` in
/// `scripts/lib/tui.sh` holds the same number, and a run.sh row pins the two. A change to how a
/// verb is called, its arguments or what it writes raises both in one PR. It was 6 from a sub verb
/// whose plugin faults or drops a write appending a line to the hook's `trace/` folder (#2119). It
/// was 7 from Stop's session id moving from review-gate's `session-id`, gone, into the session
/// plugin under `sub-reconcile` (#2112). It is 8 since `sub-idle` writes TeammateIdle's wake on
/// the pane through the pane-state plugin, in place of agent-state's `wake`, gone (#2112). It is 9
/// since a dispatched verb prints on stdout the one line of hook JSON a plugin plans
/// ([`plugin::Effects`]), which `hook_run` hands to Claude Code for `sub-reconcile` alone (#2112).
pub const ABI: u32 = 9;

/// How a `hook` run ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    /// The work is done. A verb's write that cannot happen is no failure: a hook drops it
    /// and the next event writes again ([`apply`]). A `sub-*` verb or `session` whose plugin
    /// failed, panicked or planned a write beyond its grant is done too: the fault is the trace's
    /// (#2119, #2112). A plugin's state call is not such a write ([`Exit::Failed`]).
    Done,
    /// The work failed: `--abi`, when it cannot write its number, with nothing on stderr. And with
    /// why on stderr: every verb, `acct-note` too, whose TMUX_PANE is set, not empty, and no
    /// pane id, before any tmux call or write (#2358); every verb but `acct-note`, when the walk
    /// to the claude above the hook cannot read a process on its way (#1750, #1992); a `sub-*`
    /// verb whose payload names another event, `session` whose payload names none of its events
    /// (#2112), or a `sub-*` verb or `session` whose read of
    /// `@cockpit_trace` and the plugins' switches in a tmux pane failed or found a value that names
    /// no mode or no switch (#2119), or whose clock is before 1970 (#2112), or whose state call
    /// tmux refused or did not answer, after its files and its line are written (#2112), and
    /// `acct-note` with a state folder and a clock before 1970 (#2351), and `acct-note` at a
    /// closing edge whose `@cockpit_switch`
    /// [`switch_mode`](crate::data::accounts::switch_mode) refuses or tmux does not answer, or
    /// whose `if-shell` tmux refuses (#1604).
    Failed,
    /// Refused before any work: another ABI, a verb this binary does not have, or a call of
    /// another shape.
    Refused,
    /// The hook is a nested claude's: one that another Claude Code started, as a claude -p that
    /// the pane's claude runs from its Bash tool, whose hooks name the pane too (#1750, #1992). The
    /// verb did nothing, and the thin entry writes nothing on the pane.
    Nested,
}

impl Exit {
    /// The process exit status. Never 2.
    pub fn code(self) -> i32 {
        match self {
            Exit::Done => 0,
            Exit::Failed => 1,
            Exit::Refused => 3,
            Exit::Nested => 4,
        }
    }
}

/// A verb this binary has: one per hook event agent-state sends here. None takes an argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verb {
    /// SubagentStart: a `start` row.
    SubStart,
    /// SubagentStop: a `stop` row.
    SubStop,
    /// TeammateIdle: an `idle` row.
    SubIdle,
    /// SessionEnd: the session's subagent log, set and list of written files dropped, and those
    /// nobody wrote for 7 days, and the session's end on the pane: off with its marks and counts,
    /// and the folder it found put back (#323, #2112).
    SubEnd,
    /// Stop: the in-flight set to the `.live` file, or a `bail` row, and the turn's end on the
    /// pane: done with auto mode's account-auto, or only the counts while a task holds it (#310,
    /// #1561, #2112), and the pane's ◆ through the review-gate plugin, with the recount when it
    /// changes (#2112). Its payload is read whole, within [`input::STOP_WAIT`] ([`input::bounds`], #743).
    SubReconcile,
    /// SessionStart, UserPromptSubmit or CwdChanged, as the payload names it: the session's id,
    /// folder and transcript as the pane's options (#1624, #2112), and in a pane a SessionStart's
    /// off and a prompt's running.
    Session,
    /// PreToolUse: running on the pane, with its own part, and a waiting ask with a key ends only on
    /// a call of the agent that asked (#1403, #2112).
    PreTool,
    /// PostToolUse: running on the pane, with its own part, a file tool's file in the session's list
    /// (#1658) and a TaskStop's `kill` or `kill-tm` row (#2112).
    PostTool,
    /// PermissionRequest: needs-input on the pane, after the ask's key and text, with its own part,
    /// in one call (#1330, #1403, #2112).
    NeedsInput,
    /// PostToolUseFailure or StopFailure, as the payload names it: a failed tool's running, as
    /// PostToolUse's, unless the person stopped it, and a failed turn's error with auto mode's
    /// account-auto, unless a subagent's call failed, each with the pane's own part in one call
    /// (#1331, #1604, #1704, #2112).
    Error,
    /// Notification: needs-input for a permission prompt, an elicitation dialog or, with no type,
    /// the permission text, and off at idle for an idle prompt or the idle text, each with the
    /// pane's own part in one call (#157, #1330, #1908, #2112), and the agent view's relayed types,
    /// its mark and for agent_needs_input needs-input, then its poller's start (#174).
    Notify,
}

impl Verb {
    fn of(name: &str) -> Option<Verb> {
        Some(match name {
            "sub-start" => Verb::SubStart,
            "sub-stop" => Verb::SubStop,
            "sub-idle" => Verb::SubIdle,
            "sub-end" => Verb::SubEnd,
            "sub-reconcile" => Verb::SubReconcile,
            "session" => Verb::Session,
            "pre-tool" => Verb::PreTool,
            "post-tool" => Verb::PostTool,
            "needs-input" => Verb::NeedsInput,
            "error" => Verb::Error,
            "notify" => Verb::Notify,
            _ => return None,
        })
    }
}

/// What `--abi <N> <name>` runs: one of agent-state's [`Verb`]s, agent-context's `acct-note`,
/// which keeps a pane's reading for its account (#1603), or
/// `launch`, the gate alone, which agent-state runs before it writes on the pane (#1992). None
/// takes an argument: the pane comes in TMUX_PANE.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Call {
    Sub(Verb),
    AcctNote,
    Launch,
}

impl Call {
    fn of(name: &str) -> Option<Call> {
        match name {
            "acct-note" => Some(Call::AcctNote),
            "launch" => Some(Call::Launch),
            _ => Verb::of(name).map(Call::Sub),
        }
    }
}

/// The first of the hook's folders in `root`, the state folder's `tmux-cockpit/`, that
/// [`crate::store::present_dir`] refuses, as it words the refusal. The hook writes nothing in a
/// refused `subs/`, `accounts/` or `trace/`, and the readers of the first two take nothing from
/// it. `writes/` holds it too, as its writer is the hook's writes plugin (#1936), and `review/`,
/// whose writer is the review-gate plugin, which keeps no rewake count in a refused one (#2112).
/// The board puts the line on its footer (#1921). None while each one is private or missing.
pub fn refused_dir(root: &std::path::Path) -> Option<String> {
    let me = crate::store::euid();
    plan::Dir::ALL
        .iter()
        .find_map(|d| crate::store::present_dir(&root.join(d.name()), me).err())
}

/// `cockpit-tui trace [%N|<session-id>] [--json|--otlp]`, the hook trace's reader ([`trace::main`],
/// #2119). It is a top-level verb, not a hook verb: no script calls it, so the [`ABI`] is
/// unchanged.
pub fn trace_main(args: &[String]) -> i32 {
    trace::main(args)
}

/// `cockpit-tui concede LINE`, the concession `review-gate --concede` records for the pane it runs
/// in ([`review::main`], #52, #2112). A top-level verb, not a hook verb: it reads no payload, so the
/// [`ABI`] is unchanged.
pub fn concede_main(args: &[String]) -> i32 {
    review::main(args)
}

/// `cockpit-tui hook <args>`, writing to stdout.
pub fn main(args: &[String]) -> i32 {
    run(args, &mut std::io::stdout().lock()).code()
}

/// `--abi` writes [`ABI`] and a newline to `out`. `--abi <N> <verb>` runs the verb on
/// stdin's payload, or is refused: N is not [`ABI`], the verb is not one this binary has, or an
/// argument follows it. Each refusal says why on stderr, and a failed stderr write changes
/// nothing.
pub fn run(args: &[String], out: &mut impl Write) -> Exit {
    match args {
        [a] if a == "--abi" => match writeln!(out, "{ABI}").and_then(|()| out.flush()) {
            Ok(()) => Exit::Done,
            Err(_) => Exit::Failed,
        },
        [a, n, verb, rest @ ..] if a == "--abi" => {
            let v = if n.parse::<u32>().ok() != Some(ABI) {
                Err(format!("hook ABI {n} asked, this binary's is {ABI}"))
            } else if let Some(v) = Call::of(verb) {
                rest.is_empty().then_some(v).ok_or_else(|| format!("{verb} takes no argument"))
            } else {
                Err(format!("no verb {verb} in this binary"))
            };
            match v {
                Ok(v) => match gate(v, crate::data::launch) {
                    Ok(true) => ends(verb, edge(v, None, out)),
                    Ok(false) => {
                        if matches!(v, Call::Launch) {
                            nested_launch();
                        }
                        Exit::Nested
                    }
                    Err(why) => ends(verb, edge(v, Some(why), out)),
                },
                Err(why) => refuse(&why),
            }
        }
        _ => refuse("use hook --abi, or hook --abi <N> <verb>"),
    }
}

/// #2797: `launch`'s answer for a nested claude, one line in the log, so a person can see that its
/// caller wrote nothing on the pane: agent-state's account-mod asks it before each word of the
/// account mod, and agent-context before its status line. The pane is TMUX_PANE when [`env::pane`]
/// takes it, `-` when it does not. A nested claude's hook verbs log nothing, as each of its events
/// would add a line.
fn nested_launch() {
    let pane = env::pane(std::env::var_os("TMUX_PANE").as_deref()).ok().flatten();
    crate::data::log(&format!(
        "hook launch {}: a nested claude, so the caller writes nothing on the pane",
        pane.as_deref().unwrap_or("-")
    ));
}

fn refuse(why: &str) -> Exit {
    crate::out::err_line(format_args!("cockpit-tui: hook: {why}"));
    Exit::Refused
}

/// Whether the hook may act for the claude above it ([`crate::data::launch`], #1750, #1992).
/// True lets the verb run, and a nested claude's hook is false and ends in [`Exit::Nested`]. A
/// walk that cannot read a process is why, which fails the verb ([`edge`]). `acct-note` is
/// agent-context's, the status line's, no hook's, and asks nothing. `launch` is the walk, a
/// function for the test.
fn gate(c: Call, launch: impl FnOnce() -> Launch) -> Result<bool, String> {
    if matches!(c, Call::AcctNote) {
        return Ok(true);
    }
    acts(launch())
}

/// How `verb`'s work ends: done, or failed with why on stderr and one line in the log
/// ([`crate::data::log`], #2699): `hook <verb> <pane>: failed, <kind>`, the pane TMUX_PANE when
/// [`env::pane`] takes it and `-` when it does not, and the fault's [`crate::data::Kind`] word,
/// or `hook <verb> <pane>: failed` for a kind with no word. The line holds none of the why's
/// words, which can name a pane or a folder. A fault of [`Kind::NoServer`] writes no line: the
/// hook had no work to do and nobody to tell, and with the scrub off it would make the state
/// folder only to hold that line (#2119).
fn ends(verb: &str, done: Result<(), Fault>) -> Exit {
    match done {
        Ok(()) => Exit::Done,
        Err(f) => {
            crate::out::err_line(format_args!("cockpit-tui: hook: {}", f.why));
            if f.kind != Kind::NoServer {
                let pane = env::pane(std::env::var_os("TMUX_PANE").as_deref()).ok().flatten();
                let kind = f.kind.word().map(|w| format!(", {w}")).unwrap_or_default();
                crate::data::log(&format!("hook {verb} {}: failed{kind}", pane.as_deref().unwrap_or("-")));
            }
            Exit::Failed
        }
    }
}

/// The dispatcher's one read ([`options_and_reads`]), named `hook read` in the log's line for a
/// cut answer (#2699).
fn hook_read(names: &[&str], pane: Option<&str>, reads: &[&str]) -> Result<(Vec<String>, Vec<String>, u32), Fault> {
    options_and_reads("hook read", names, pane, reads)
}

/// A verb at the edge, once `gate` let it run or faulted, `fault` its why: stdin and the
/// environment read once, then its work. A fault fails the verb with its why, and no other verb
/// reads stdin then. `sub-reconcile` still runs its dispatch with review-gate alone
/// ([`plugins::FAULTED`]), whose concession and rewake cap need no board, as an uncapped /goal
/// chain is the costly failure (#1992, #2112). Its own error follows the walk's. A TMUX_PANE that
/// is set, not empty, and no pane id fails the verb there, before any work ([`env::read`], #2358).
/// `launch` has none and reads no stdin: its answer is the gate's. A sub verb's payload,
/// `session`'s too, is typed ([`event::read`]), `session`'s by the event it names, and one that
/// names another event is the verb's error. Then the dispatcher runs it ([`dispatch::sub`]), and
/// its trace line counts its time from the edge's start, so the payload read is in it. The session
/// plugin writes the pane's options only in a tmux pane ([`env::Env::tmux_pane`]): a hook outside
/// tmux reaches no server (#2069). `acct-note` plans its writes and makes them in the hook's
/// folders ([`files`]). A sub verb's payload, and `session`'s, ends at the close of its JSON value,
/// on one line or several (#2340, #2112), under the verb's [`input::bounds`]. acct-note's is
/// agent-context's line, a pane id and a reading, which no JSON parse takes. A sub verb's planned
/// line goes to `out`.
fn edge(c: Call, fault: Option<String>, out: &mut dyn Write) -> Result<(), Fault> {
    let start = Instant::now();
    let (wait, max, end) = match (c, &fault) {
        (Call::Sub(v @ Verb::SubReconcile), Some(_)) => input::bounds(Some(v)),
        (_, Some(why)) => return Err(why.clone().into()),
        (Call::Launch, None) => return Ok(()),
        (Call::Sub(v), None) => input::bounds(Some(v)),
        (Call::AcctNote, None) => input::bounds(None),
    };
    let payload = input::read(input::stdin(), wait, max, end);
    if let Some(why) = fault {
        let armed = env::read().map_err(Fault::from).and_then(|env| {
            let ev = event::read(Verb::SubReconcile, &payload)?;
            ev.agrees()?;
            let cut = input::cut(&payload, max);
            dispatch::sub(&env, &ev, plugins::FAULTED, start, cut, true, hook_read, out)
        });
        return Err(match armed {
            Ok(()) => why,
            Err(e) => format!("{why}; {e}"),
        }
        .into());
    }
    let env = env::read()?;
    match c {
        Call::Sub(v) => {
            let ev = event::read(v, &payload)?;
            ev.agrees()?;
            dispatch::sub(&env, &ev, plugins::ALL, start, input::cut(&payload, max), false, hook_read, out)
        }
        Call::AcctNote => {
            let mut edge = None;
            files(&env, clock(), |root, now| {
                let kept = |n: &str| crate::data::accounts::reading(root, n);
                let note = plan::note(&payload, now, &crate::data::note_account_at, &kept);
                let op = note.map(|n| {
                    edge = n.edge;
                    n.op
                });
                Ok(op.into_iter().collect())
            })?;
            edge.map_or(Ok(()), |(pane, name)| auto_edge(&pane, &name)).map_err(Fault::from)
        }
        Call::Launch => Ok(()),
    }
}

/// #1604: auto mode at the closing edge of account `name`, which the reading `pane`'s status line
/// passed has just closed ([`plan::note`]). With `@cockpit_switch auto`
/// ([`switch_mode`](crate::data::accounts::switch_mode), the mode rule `accounts auto` reads
/// too), tmux starts agent-state's `account-auto-all` apart, through `run-shell -b`, as it starts
/// `account-auto` at a turn's end (`panestate::auto_part`) and `sweep` (cockpit.tmux): a switch of
/// each idle pane on the account must not hold the status line. A server cockpit.tmux has not
/// loaded has no `@cockpit_state_cmd`, and starts nothing. A mode it does not know is an error,
/// which hook_run shows: the reading is kept by then. So is an `if-shell` tmux refuses, as for a
/// pane gone since the reading: the edge comes once, so a start that did not happen must not be
/// silent. One tmux does not answer says it may still start
/// ([`WriteError`](crate::data::WriteError)). An account's name is letters, digits, `-`
/// and `_` (accounts::find), so it needs no quoting in tmux's command or sh's.
fn auto_edge(pane: &str, name: &str) -> Result<(), String> {
    if crate::data::accounts::switch_mode()? {
        let run = format!("run-shell -b \"exec #{{@cockpit_state_cmd}} account-auto-all {name}\"");
        crate::data::tmux_write_said(&["if-shell", "-F", "-t", pane, "#{@cockpit_state_cmd}", &run])
            .map_err(|e| e.refused_as(|e| format!("tmux started no account-auto-all for {name}: {e}")))?;
    }
    Ok(())
}

/// The writes `ops` plans from the state folder and `clock`, made in the hook's folders. No
/// state folder writes nothing, and a clock before 1970 is the verb's error before any write
/// ([`now`], #2351). `acct-note` also asks tmux for the
/// pane's account, by the board's rule ([`crate::data::note_account_at`], none for a pane the
/// account mod bills to another account, #1817), and then reads that
/// account's file: one it cannot read keeps it from writing. The state folder before it is two
/// variables read, no file. An `ops` that fails writes nothing, and its error is the verb's: a sub
/// verb's read of `@cockpit_trace` and the plugins' switches (#2119).
fn files(
    env: &env::Env,
    clock: Option<Duration>,
    ops: impl FnOnce(&std::path::Path, u64) -> Result<Vec<plan::Op>, String>,
) -> Result<(), String> {
    let Some(root) = env.root() else {
        return Ok(());
    };
    let now = now(clock)?.as_secs();
    apply::apply(&root, &ops(&root, now)?);
    Ok(())
}

/// The time of the call since the unix epoch, or none for a clock before 1970, which [`now`]
/// makes the verb's error.
fn clock() -> Option<Duration> {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).ok()
}

/// The call's time since the unix epoch from `clock` ([`clock`]), or the verb's error for a
/// clock before 1970: a dispatched verb's ([`dispatch::sub`], #2112) and `acct-note`'s
/// ([`files`], #2351). The trace line's `at` needs its second, so no line can name this fault,
/// and a value in its place would be a fallback.
fn now(clock: Option<Duration>) -> Result<Duration, String> {
    clock.ok_or_else(|| "the clock is before 1970, so the hook writes nothing".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #1750: a verb's failure ends in exit 1, with its reason on stderr: never 0, which reads as
    /// done, and never 2, which Claude Code reads as a block.
    #[test]
    fn a_verbs_failure_exits_1() {
        assert_eq!(ends("session", Ok(())), Exit::Done);
        assert_eq!(
            ends("session", Err("cannot read the environment of claude 8".to_string().into())),
            Exit::Failed
        );
        assert_eq!(Exit::Failed.code(), 1);
    }

    /// #1992: the claude above the hook decides for every verb but `acct-note`, which never asks.
    /// A nested claude's hook does nothing, an unread walk is why, and a hook with a top claude
    /// above it, or none, runs its verb.
    #[test]
    fn a_nested_claudes_hook_exits_4_and_acct_note_never_asks() {
        let why = "cannot read the environment of claude 8";
        for c in [
            Call::Launch,
            Call::Sub(Verb::Session),
            Call::Sub(Verb::SubStart),
            Call::Sub(Verb::Notify),
        ] {
            assert_eq!(gate(c, || Launch::Nested), Ok(false), "{c:?}");
            assert_eq!(gate(c, || Launch::Unread(why.into())), Err(why.to_string()), "{c:?}");
            assert_eq!(gate(c, || Launch::Top), Ok(true), "{c:?}");
            assert_eq!(gate(c, || Launch::NoClaude), Ok(true), "{c:?}");
        }
        assert_eq!(gate(Call::AcctNote, || unreachable!("acct-note asks nothing")), Ok(true));
        assert_eq!(Exit::Nested.code(), 4);
    }

    /// #1992, #2112: a walk that faults fails every verb with its why, before any stdin read, but
    /// `sub-reconcile`, which reads its payload for review-gate's concession and cap first.
    #[test]
    fn a_faulted_walk_fails_the_verb_with_its_why() {
        let why = "cannot read the environment of claude 8".to_string();
        for c in [Call::Launch, Call::AcctNote, Call::Sub(Verb::Session), Call::Sub(Verb::SubStop)] {
            assert_eq!(edge(c, Some(why.clone()), &mut std::io::sink()), Err(why.clone().into()), "{c:?}");
        }
    }

    /// #2351: a clock before 1970 is `acct-note`'s error, in the dispatched verbs' words, and
    /// no write is planned or made.
    #[test]
    fn a_clock_before_1970_is_acct_notes_error_and_writes_nothing() {
        let f = apply::tests::fixture("files-clock-before");
        let env = env::Env::state_home(f.0.to_str().unwrap());
        let got = files(&env, None, |_, _| unreachable!("no write is planned"));
        assert_eq!(got, Err("the clock is before 1970, so the hook writes nothing".to_string()));
        assert!(!f.0.join("tmux-cockpit").exists());
    }

    /// #2351: a clock after 1970 hands its second to the plan.
    #[test]
    fn a_clock_after_1970_plans_the_writes_at_its_second() {
        let f = apply::tests::fixture("files-clock-after");
        let env = env::Env::state_home(f.0.to_str().unwrap());
        let mut at = None;
        let got = files(&env, Some(Duration::from_secs(5)), |_, now| {
            at = Some(now);
            Ok(Vec::new())
        });
        assert_eq!((got, at), (Ok(()), Some(5)));
    }
}
