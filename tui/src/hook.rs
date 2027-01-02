//! The Claude Code hooks' verbs (epic #1618). `hook_run` in `scripts/lib/tui.sh`, the thin entry,
//! calls `cockpit-tui hook --abi <N> <verb>` with the hook's payload on stdin. The verbs so far
//! are agent-state's five `sub-*`, the subagent log's writers (#1621, [`subs`]), its `pre-tool`
//! and `post-tool`, PreToolUse's and PostToolUse's running (#2112), its `needs-input`,
//! PermissionRequest's ask and state (#2112), its `error`, PostToolUseFailure's running and
//! StopFailure's error (#2112), its `notify`, a Notification's needs-input or idle (#2112),
//! agent-context's `statusline`, the status line with its writes, and `job-mark` ([`statusline`],
//! #1627), the session's id, folder and transcript as
//! pane options: agent-state's `session` and, for Stop's id, `sub-reconcile` ([`session`], #1624),
//! and `launch`, which agent-state runs before it writes on the pane (#1992). `--abi` alone is what the config load asks.
//!
//! Every verb but a background worker's status line first asks how the claude above the hook was started (`gate`): a
//! nested claude's hook does nothing and exits 4 (#1750, #1992). A walk that faults fails the verb,
//! and `sub-reconcile` still runs review-gate's concession and rewake cap first ([`edge`], #2112).
//!
//! The exit set is closed: 0, 1, 3 or 4, never 2. Claude Code reads a hook's exit 2 as a block on
//! PreToolUse, UserPromptSubmit and Stop (<https://code.claude.com/docs/en/hooks>, "Exit code 2
//! behavior per event"). `hook_run` drops this binary's stdout but sub-reconcile's, session's
//! (#2672), needs-input's (#1507) and statusline's, logs its stderr's first line on an exit 1 (#1986), says nothing on an exit 4, and
//! returns 0 on an exit 0 alone. Its callers exit 0 whatever it returns, and this side never offers it a 2. Nothing goes
//! to stdout but `--abi`'s number, the line a plugin plans ([`dispatch::sub`]) and the status line.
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
//! reads both with one tmux call. The status line keeps its account's reading by [`plan::note`], whose edge also
//! reads the file of the pane's account, after tmux names that account. The session plugin writes
//! tmux options, not files, by the rules [`session`] holds.
use crate::data::accounts::due::{self, Due};
use crate::data::{Fault, Kind, Launch, Payer, acts, options_and_reads};
use crate::refused::Refused;
use std::io::Write;
use std::time::{Duration, Instant, SystemTime};

mod apply;
mod dispatch;
mod env;
mod event;
mod input;
pub(crate) mod plan;
pub(crate) mod plugin;
pub(crate) mod plugins;
pub(crate) mod review;
mod session;
mod statusline;
pub mod subs;
pub(crate) mod trace;

pub(crate) use review::queued;

/// The hook ABI: the number the thin entries and this binary agree on. `HOOK_ABI` in
/// `scripts/lib/tui.sh` holds the same number, and no test compares the two. A change to how a
/// verb is called, its arguments or what it writes raises both in one PR. It was 6 from a sub verb
/// whose plugin faults or drops a write appending a line to the hook's `trace/` folder (#2119). It
/// was 7 from Stop's session id moving from review-gate's `session-id`, gone, into the session
/// plugin under `sub-reconcile` (#2112). It is 8 since `sub-idle` writes TeammateIdle's wake on
/// the pane through the pane-state plugin, in place of agent-state's `wake`, gone (#2112). It was 9
/// from a dispatched verb printing on stdout the one line of hook JSON a plugin plans
/// ([`plugin::Effects`]), which `hook_run` handed to Claude Code for `sub-reconcile` (#2112). It
/// was 9 until `hook_run` handed it on for `session` too, the start note of a resume or a /clear
/// (#2672), and was 10 until `acct-note` kept a closing edge in `accounts/<name>.due` (#2952). It was
/// 11 until the session plugin wrote `@cockpit_sandboxed` on the pane (#3043), and 12 until it kept
/// or took off the name an agent gave the pane, and said it in the start note (#3064). It was 13 until
/// it did so with the pane's description too, and a prompt after a branch change said so (#3064). It was
/// 14 until `statusline` drew agent-context's line and made its writes, in place of `acct-note`, gone (#1627). It was
/// 15 until `launch` printed the test that agent-state's own writes start with (#3070), and 16 until `session` asked
/// for a name and a description at a prompt, and Stop's `sub-reconcile` gave the pane those left out (#3112). It was 17
/// until `session` asked no more: its prompt prints a line only after a branch change (#3230). It was 18
/// until `post-tool` and `session` kept the skills and MCP servers a session used, in `used/` (#3238). It was 19
/// until `statusline` wrote `@cockpit_rl_from`, and the limits only for the login (#3254), and 20 until the state verbs wrote `behind`, `@cockpit_turn` and
/// `@cockpit_behind`, and no count of held tasks (#3238). It was 21 until `session` kept `@cockpit_desc_at` and asked
/// after a description 30 minutes old too (#3281). It was 22 until `session`'s words on the pane's name asked for no
/// command, and its prompt asked only where Claude Code runs the command without a question (#3404). It was 23
/// until `session` kept where its claude takes messages (#3406), and 24 until the state verbs marked a claude with a key or
/// token of its own (#3408). It was 25 until `hook_run` handed stdout on for `needs-input`, the board's answer to an ask
/// (#1507), and 26 until `statusline` wrote `@cockpit_pr` (#3439). It was 27 until `session` wrote
/// `@cockpit_rl_from` for a new session, so its limits count from the first answer (#3238), and 28 until
/// it read `@cockpit_numbers` and its reminder had words on them (#3439). It was 29 until `needs-input` waited for the board's
/// answer to a finished plan too (#3467), and 30 until `msg back`, which the mod calls, marked what it names as told,
/// `msg untold` took that back, and SessionEnd left no wakes (#3473). It was 31 until a full
/// `@cockpit_behind` kept its newest tasks (#3478), and 32 until `tool-batch` came and `@panestate_ask` kept a list (#3477). It was 33
/// until each ask there had a mark of its call (#3477), and 34 until the state verbs wrote `@cockpit_unseen` and
/// `@cockpit_asked` (#3482).
pub const ABI: u32 = 35;

/// How a `hook` run ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    /// The work is done. A verb's write that cannot happen is no failure: a hook drops it
    /// and the next event writes again ([`apply`]). A `sub-*` verb or `session` whose plugin
    /// failed, panicked or planned a write beyond its grant is done too: the fault is the trace's
    /// (#2119, #2112). A plugin's state call is not such a write ([`Exit::Failed`]).
    Done,
    /// The work failed: `--abi`, when it cannot write its number, with nothing on stderr. And with
    /// why on stderr: every verb whose TMUX_PANE is set, not empty, and no
    /// pane id, before any tmux call or write (#2358), which `statusline` says after its line; every verb, when the walk
    /// to the claude above the hook cannot read a process on its way (#1750, #1992); a `sub-*`
    /// verb whose payload names another event, `session` whose payload names none of its events
    /// (#2112), or a `sub-*` verb or `session` whose read of
    /// `@cockpit_trace` and the plugins' switches in a tmux pane failed or found a value that names
    /// no mode or no switch (#2119), or whose clock is before 1970 (#2112), or whose state call
    /// tmux refused or did not answer, after its files and its line are written (#2112), and
    /// `statusline` with a clock before 1970 (#2351). What the hook tells the client itself, as a review
    /// not handed over or a start of auto mode that did not come, is no failure.
    Failed,
    /// Refused before any work: another ABI, a verb this binary does not have, or a call of
    /// another shape.
    Refused,
    /// The hook is a nested claude's: one that another Claude Code started, as a claude -p that
    /// the pane's claude runs from its Bash tool, whose hooks name the pane too (#1750, #1992). The
    /// verb did nothing, and the thin entry writes nothing on the pane. Or it is that of a claude
    /// that a restart or an account switch replaced, and tmux refused its write ([`crate::data::replaced`], #3070).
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
    /// off and a prompt's running. A UserPromptExpansion writes a typed skill's name to the session's `used/` file alone (#3238).
    Session,
    /// PreToolUse: running on the pane, with its own part. It ends no ask (#1403, #2112).
    PreTool,
    /// PostToolUse: running on the pane, with its own part, a file tool's file in the session's list
    /// (#1658), a skill's or an MCP server's first use in its `used/` file (#3238), and a TaskStop's `kill` or `kill-tm` row (#2112).
    PostTool,
    /// PostToolBatch: an agent's calls of one batch are all over, and so are its asks (#3477).
    ToolBatch,
    /// PermissionRequest: needs-input on the pane, after the ask joins the open ones, with its own part,
    /// in one call (#1330, #1403, #2112). For an AskUserQuestion or a finished plan it then waits for the board's answer
    /// ([`crate::ask::answer`], #1507, #3467).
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
            "tool-batch" => Verb::ToolBatch,
            "needs-input" => Verb::NeedsInput,
            "error" => Verb::Error,
            "notify" => Verb::Notify,
            _ => return None,
        })
    }
}

/// What `--abi <N> <name>` runs: one of agent-state's [`Verb`]s, agent-context's `statusline`
/// and `job-mark` ([`statusline`]), or
/// `launch`, the gate alone, which agent-state runs before it writes on the pane (#1992). None
/// takes an argument: the pane comes in TMUX_PANE.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Call {
    Sub(Verb),
    Statusline,
    JobMark,
    Launch,
}

impl Call {
    fn of(name: &str) -> Option<Call> {
        match name {
            "statusline" => Some(Call::Statusline),
            "job-mark" => Some(Call::JobMark),
            "launch" => Some(Call::Launch),
            _ => Verb::of(name).map(Call::Sub),
        }
    }
}

/// The first of the hook's folders in `root`, the state folder's `tmux-cockpit/`, that
/// [`crate::store::present_dir`] refuses, as it words the refusal. The hook writes nothing in a
/// refused `subs/`, `accounts/` or `trace/`, and the readers of the first two take nothing from
/// it. `writes/` holds it too, as its writer is the hook's writes plugin (#1936), `review/`,
/// whose writer is the review-gate plugin, which keeps no rewake count in a refused one (#2112),
/// and `msg/`, where the session plugin makes no /clear link in a refused one (#2676).
/// The board puts the line on its footer (#1921). None while each one is private or missing.
pub(crate) fn refused_dir(root: &std::path::Path) -> Option<Refused> {
    let me = crate::store::euid();
    plan::Dir::ALL.iter().find_map(|d| {
        let dir = root.join(d.name());
        let (why, open) = crate::store::check_dir(&dir, me).err()?;
        let shown = crate::store::home_path(&dir.display().to_string());
        let said = if open {
            format!("others can open {shown}. Run chmod 700 on it")
        } else {
            format!("{shown} can't be used. It must be a folder of your own")
        };
        Some(Refused::new(why, said))
    })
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
                    Ok(true) => {
                        if let Some(pane) = env::read().ok().as_ref().and_then(env::Env::tmux_pane) {
                            crate::data::speaks_for(pane);
                        }
                        let done = edge(v, None, out);
                        if crate::data::replaced() { Exit::Nested } else { ends(verb, done) }
                    }
                    Ok(false) => Exit::Nested,
                    Err(why) => ends(verb, edge(v, Some(why), out)),
                },
                Err(why) => refuse(&why),
            }
        }
        _ => refuse("use hook --abi, or hook --abi <N> <verb>"),
    }
}

fn refuse(why: &str) -> Exit {
    crate::out::err_line(format_args!("cockpit-tui: hook: {why}"));
    Exit::Refused
}

/// Whether the hook may act for the claude above it ([`crate::data::launch`], #1750, #1992).
/// True lets the verb run, and a nested claude's hook is false and ends in [`Exit::Nested`]. A
/// walk that cannot read a process is why, which fails the verb ([`edge`]). A background worker's
/// status line asks nothing. `launch` is the walk, a function for the test.
fn gate(c: Call, launch: impl FnOnce() -> Launch) -> Result<bool, String> {
    // a worker's run writes on no pane, and has none above it to ask of
    if matches!(c, Call::Statusline | Call::JobMark) && statusline::worker() {
        return Ok(true);
    }
    acts(launch())
}

/// How `verb`'s work ends: done, or failed with why on stderr and one line in the log
/// ([`crate::data::log`], #2699): `hook <verb> <pane>: failed, <kind>`, the pane TMUX_PANE when
/// [`env::pane`] takes it and `-` when it does not, and the fault's [`crate::data::Kind`] word,
/// or the why itself for a kind with no word, its secrets hidden, so a turn's end that was lost can be
/// explained. A fault of [`Kind::NoServer`] writes no line: the
/// hook had no work to do and nobody to tell, and with the scrub off it would make the state
/// folder only to hold that line (#2119).
fn ends(verb: &str, done: Result<(), Fault>) -> Exit {
    match done {
        Ok(()) => Exit::Done,
        Err(f) => {
            crate::out::err_line(format_args!("cockpit-tui: hook: {}", f.why));
            if f.kind != Kind::NoServer {
                let pane = env::pane(std::env::var_os("TMUX_PANE").as_deref()).ok().flatten();
                let why = f
                    .kind
                    .word()
                    .map_or_else(|| crate::panel::redact::redact_clean(&f.why).0, String::from);
                crate::data::log(&format!("hook {verb} {}: failed, {why}", pane.as_deref().unwrap_or("-")));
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
/// `launch` has none and reads no stdin: its answer is the gate's, and in a tmux pane it prints the
/// test agent-state's own writes start with ([`crate::data::spoken_test`], #3070). A sub verb's payload,
/// `session`'s too, is typed ([`event::read`]), `session`'s by the event it names, and one that
/// names another event is the verb's error. Then the dispatcher runs it ([`dispatch::sub`]), and
/// its trace line counts its time from the edge's start, so the payload read is in it. The session
/// plugin writes the pane's options only in a tmux pane ([`env::Env::tmux_pane`]): a hook outside
/// tmux reaches no server (#2069). `statusline` is [`status_line`]. A sub verb's payload, and `session`'s, ends at the close of its JSON value,
/// on one line or several (#2340, #2112), under the verb's [`input::bounds`]. A sub verb's planned
/// line goes to `out`.
fn edge(c: Call, fault: Option<String>, out: &mut dyn Write) -> Result<(), Fault> {
    let start = Instant::now();
    let (wait, max) = match (c, &fault) {
        (Call::Sub(v @ Verb::SubReconcile), Some(_)) => input::bounds(Some(v)),
        (_, Some(why)) => return Err(why.clone().into()),
        (Call::Launch, None) => {
            if let Some(test) = crate::data::spoken_test() {
                say(out, &format!("{test}\n"));
            }
            return Ok(());
        }
        (Call::Sub(v), None) => input::bounds(Some(v)),
        (Call::Statusline | Call::JobMark, None) => input::bounds(None),
    };
    let payload = input::read(input::stdin(), wait, max);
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
    match c {
        Call::Sub(v) => {
            let env = env::read()?;
            let ev = event::read(v, &payload)?;
            ev.agrees()?;
            dispatch::sub(&env, &ev, plugins::ALL, start, input::cut(&payload, max), false, hook_read, out)
        }
        Call::Statusline => status_line(&payload, out),
        Call::JobMark => {
            if let Some(m) = statusline::mark(&payload).filter(|_| statusline::worker()) {
                say(out, &m);
            }
            Ok(())
        }
        Call::Launch => Ok(()),
    }
}

/// Writes `line` to `out`. Nobody reads the status line of a run that was cancelled.
fn say(out: &mut dyn Write, line: &str) {
    let _ = out.write_all(line.as_bytes()).and_then(|()| out.flush());
}

/// The status line of `payload` ([`statusline`]): its writes on the pane, the account's reading, then
/// the line, which a failed write does not hold back. A run with no pane and no worker's prints nothing,
/// and bad input is no error.
fn status_line(payload: &[u8], out: &mut dyn Write) -> Result<(), Fault> {
    let time = clock();
    let Some(mut seen) = statusline::read(payload, now(time)?.as_secs()) else {
        return Ok(());
    };
    let env = env::read();
    let root = env.as_ref().ok().and_then(env::Env::root);
    seen.used = root.map_or([0; 2], |r| plugins::used::count(&r, &seen.sid));
    let room = statusline::room(std::env::var("COLUMNS").ok().as_deref());
    if statusline::worker() {
        say(
            out,
            &seen.line(
                room,
                &statusline::Look::shipped(Payer::Login {
                    name: None,
                    answer: crate::data::Answer::Seen,
                }),
                statusline::mark(payload).as_deref(),
            ),
        );
        return Ok(());
    }
    let done = env.map(|env| {
        let Some(pane) = env.pane() else { return (None, Ok(())) };
        let (look, rl) = seen.write(pane);
        let kept = look.payer.limits().then(|| keep(&env, pane, rl, time)).transpose();
        let (filed, edge) = kept.as_ref().ok().cloned().flatten().unwrap_or_default();
        seen.mark(pane, &look, filed);
        if let Some((root, name, mine)) = edge {
            auto_edge(&root, &name, mine);
        }
        (Some(look), kept.map(drop))
    });
    let (look, kept) = done.unwrap_or_else(|why| (Some(statusline::Look::shipped(Payer::Unknown)), Err(why)));
    if let Some(look) = look {
        say(out, &seen.line(room, &look, None));
    }
    kept.map_err(Fault::from)
}

/// A closing edge that auto mode is to act on: the state folder, the account, and the try.
type Closing = (std::path::PathBuf, String, Due);

/// Keeps the reading `rl` of `pane` for its account ([`plan::note`], #1603): whether that is done, and the edge when it
/// closes that account. With none, a start that waits is tried again.
fn keep(env: &env::Env, pane: &str, rl: Option<&str>, time: Option<Duration>) -> Result<(bool, Option<Closing>), String> {
    let (mut edge, mut filed, mut file) = (None, false, None);
    files(env, time, |root, now| {
        let kept = |n: &str| crate::data::accounts::reading(root, n);
        let waits = |n: &str| due::read(root, n);
        if rl.is_none() && !due::any(root) {
            return Ok(Vec::new()); // most lines, so tmux is not asked for the account
        }
        let n = match plan::note(pane, rl, now, &crate::data::note_account_at, &kept, &waits) {
            Ok(Some(n)) => n,
            other => {
                filed = other.is_ok(); // no reading for the file, now or later
                return Ok(Vec::new());
            }
        };
        match n.edge {
            plan::Edge::None => {}
            plan::Edge::Drop => {
                due::take(root, &n.name);
            }
            // Before the reading, which uses the edge up. An edge that cannot be kept
            // keeps no reading either, so the next line makes the edge again. It is
            // unsaid, as any write that cannot happen is ([`apply`]).
            plan::Edge::Try(told) => {
                let mine = Due::new(now, told);
                if due::write(root, &n.name, mine).is_err() {
                    return Ok(Vec::new());
                }
                edge = Some((root.to_path_buf(), n.name.clone(), mine));
            }
        }
        file = Some((root.to_path_buf(), n.name));
        Ok(n.op.into_iter().collect())
    })?;
    // a write that failed is unsaid, so the file tells
    filed |= file.is_some_and(|(root, n)| matches!(crate::data::accounts::reading(&root, &n), Ok(Some(k)) if Some(k.as_str()) == rl));
    Ok((filed, edge))
}

/// #1604: auto mode at the closing edge of account `name`, kept as `mine` under `root`
/// ([`due`], #2952). A try that fails is said once for each edge, with why in the log, and the edge
/// stays for a later reading ([`plan::note`]).
fn auto_edge(root: &std::path::Path, name: &str, mine: Due) {
    let Err(why) = auto_start(root, name) else { return };
    if !mine.told {
        due::tell(root, name, mine);
        crate::data::say_why(&format!("auto mode didn't start for account {name} yet"), &why);
    }
}

/// One try of the edge `mine`. With `@cockpit_switch auto`
/// ([`is_auto`](crate::data::accounts::is_auto), the mode rule `accounts auto` reads too), tmux
/// starts agent-state's `account-auto-all` apart ([`start_job`](crate::data::start_job)), as it
/// starts `account-auto` at a turn's end (`panestate::auto_start`): a switch of each idle pane on
/// the account must not hold the status line. A server cockpit.tmux has not loaded has no
/// `@cockpit_state_cmd`, and starts nothing: there, and with the mode off, the edge goes. Once
/// started, `accounts auto-all` takes the edge, so of two starts one alone moves panes. One that
/// dies before that leaves the edge for a later reading. An account's name is letters, digits, `-`
/// and `_` (accounts::find), so it needs no quoting in sh's command.
fn auto_start(root: &std::path::Path, name: &str) -> Result<(), String> {
    let o = crate::data::global_options(&["@cockpit_switch", "@cockpit_state_cmd"])?;
    if !crate::data::accounts::is_auto(&o[0])? || o[1].is_empty() {
        due::take(root, name);
        return Ok(());
    }
    crate::data::start_job(&format!("{} account-auto-all {name}", o[1])).map_err(|e| {
        e.named_as(&format!("the switch of closed account {name}"), |e| {
            format!("account {name} closed, but its switch did not start: {e}; a later reading tries again")
        })
    })
}

/// The writes `ops` plans from the state folder and `clock`, made in the hook's folders. No
/// state folder writes nothing, and a clock before 1970 is the verb's error before any write
/// ([`now`], #2351). The status line also asks tmux for the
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
/// clock before 1970: a dispatched verb's ([`dispatch::sub`], #2112) and the status line's
/// (#2351). The trace line's `at` needs its second, so no line can name this fault,
/// and a value in its place would be a fallback.
fn now(clock: Option<Duration>) -> Result<Duration, String> {
    clock.ok_or_else(|| "the clock is before 1970, so the hook writes nothing".to_string())
}
