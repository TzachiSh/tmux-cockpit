//! The Claude Code hooks' verbs (epic #1618). `hook_run` in `scripts/lib/tui.sh`, the thin entry,
//! calls `cockpit-tui hook --abi <N> <verb>` with the hook's payload on stdin. The verbs so far
//! are agent-state's six `sub-*`, the subagent log's writers (#1621, [`subs`]). `--abi` alone
//! is what the config load asks.
//!
//! The exit set is closed: 0, 1 or 3, never 2. Claude Code reads a hook's exit 2 as a block on
//! PreToolUse, UserPromptSubmit and Stop (<https://code.claude.com/docs/en/hooks>, "Exit code 2
//! behavior per event"). `hook_run` drops this binary's stdout and stderr and exits 0 whatever
//! it gets, and this side never offers it a 2. Nothing goes to stdout but `--abi`'s number.
//!
//! A verb runs in four steps, a module each: [`input`] reads the payload under its bounds,
//! [`mod@env`] reads the environment once, [`plan`] turns the payload and the time into the
//! writes with no IO, and [`apply`] makes them, the only file IO.
use std::io::Write;
use std::time::SystemTime;

mod apply;
mod env;
mod input;
mod plan;
pub mod subs;

/// The hook ABI: the number the thin entries and this binary agree on. `HOOK_ABI` in
/// `scripts/lib/tui.sh` holds the same number, and a run.sh row pins the two. A change to how a
/// verb is called, its arguments or what it writes raises both in one PR: 2 since the `sub-*`
/// verbs came (#1621).
pub const ABI: u32 = 2;

/// How a `hook` run ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    /// The work is done. A verb's write that cannot happen is no failure: a hook drops it
    /// and the next event writes again ([`apply`]).
    Done,
    /// The work failed: so far only `--abi`, when it cannot write its number.
    Failed,
    /// Refused before any work: another ABI, a verb this binary does not have, or a call of
    /// another shape.
    Refused,
}

impl Exit {
    /// The process exit status. Never 2.
    pub fn code(self) -> i32 {
        match self {
            Exit::Done => 0,
            Exit::Failed => 1,
            Exit::Refused => 3,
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
    /// nobody wrote for 7 days.
    SubEnd,
    /// PostToolUse on TaskStop: a `kill` or `kill-tm` row.
    SubTaskstop,
    /// Stop: the in-flight set to the `.live` file, or a `bail` row.
    SubReconcile,
}

impl Verb {
    fn of(name: &str) -> Option<Verb> {
        Some(match name {
            "sub-start" => Verb::SubStart,
            "sub-stop" => Verb::SubStop,
            "sub-idle" => Verb::SubIdle,
            "sub-end" => Verb::SubEnd,
            "sub-taskstop" => Verb::SubTaskstop,
            "sub-reconcile" => Verb::SubReconcile,
            _ => return None,
        })
    }
}

/// `cockpit-tui hook <args>`, writing to stdout.
pub fn main(args: &[String]) -> i32 {
    run(args, &mut std::io::stdout().lock()).code()
}

/// `--abi` writes [`ABI`] and a newline to `out`. `--abi <N> <verb>` runs the verb on
/// stdin's payload, or is refused: N is not [`ABI`], the verb is not one of [`Verb`]'s, or an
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
            } else if let Some(v) = Verb::of(verb) {
                rest.is_empty().then_some(v).ok_or_else(|| format!("{verb} takes no argument"))
            } else {
                Err(format!("no verb {verb} in this binary"))
            };
            match v {
                Ok(v) => {
                    edge(v);
                    Exit::Done
                }
                Err(why) => refuse(&why),
            }
        }
        _ => refuse("use hook --abi, or hook --abi <N> <verb>"),
    }
}

fn refuse(why: &str) -> Exit {
    let _ = writeln!(std::io::stderr(), "cockpit-tui: hook: {why}");
    Exit::Refused
}

/// A verb at the edge: stdin, the environment and the clock read, the writes planned, then
/// made in the hook's folders. No state folder, or a clock before 1970, writes nothing.
fn edge(v: Verb) {
    let payload = input::read(std::io::stdin(), input::WAIT, input::MAX);
    let Some(root) = env::read().root() else {
        return;
    };
    let Ok(now) = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH) else {
        return;
    };
    apply::apply(&root, &plan::plan(v, &payload, now.as_secs()));
}
