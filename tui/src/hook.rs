//! The Claude Code hooks' verbs (epic #1618). `hook_run` in `scripts/lib/tui.sh`, the thin entry,
//! calls `cockpit-tui hook --abi <N> <verb>` with the hook's payload on stdin. The verbs so far
//! are agent-state's six `sub-*`, the subagent log's writers (#1621, [`subs`]), agent-context's
//! `acct-note`, which keeps each account's newest reading (#1603), and the session's id, folder
//! and transcript as pane options: agent-state's `session` and review-gate's `session-id`
//! ([`session`], #1624). `--abi` alone is what the config load asks.
//!
//! The exit set is closed: 0, 1 or 3, never 2. Claude Code reads a hook's exit 2 as a block on
//! PreToolUse, UserPromptSubmit and Stop (<https://code.claude.com/docs/en/hooks>, "Exit code 2
//! behavior per event"). `hook_run` drops this binary's stdout, shows its stderr's first line on
//! an exit 1 (#1986), and exits 0 whatever it gets, and this side never offers it a 2. Nothing
//! goes to stdout but `--abi`'s number.
//!
//! A verb runs in four steps, a module each: [`input`] reads the payload under its bounds,
//! [`mod@env`] reads the environment once, [`plan`] turns the payload and the time into the
//! writes with no IO, and [`apply`] makes them, the only file writes. `acct-note`'s edge also
//! reads the file of the pane's account, after tmux names that account. `session` and
//! `session-id` write tmux options, not files: [`session`] holds their read, plan and writes.
use std::io::Write;
use std::time::SystemTime;

mod apply;
mod env;
mod input;
mod plan;
mod session;
pub mod subs;

/// The hook ABI: the number the thin entries and this binary agree on. `HOOK_ABI` in
/// `scripts/lib/tui.sh` holds the same number, and a run.sh row pins the two. A change to how a
/// verb is called, its arguments or what it writes raises both in one PR: 4 since `session` and
/// `session-id` came (#1624).
pub const ABI: u32 = 4;

/// How a `hook` run ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    /// The work is done. A verb's write that cannot happen is no failure: a hook drops it
    /// and the next event writes again ([`apply`]).
    Done,
    /// The work failed, and why on stderr: `--abi`, when it cannot write its number, and
    /// `session` and `session-id`, when the walk to the claude above the hook cannot read a
    /// process on its way (#1750).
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

/// What `--abi <N> <name>` runs: one of agent-state's [`Verb`]s, agent-context's `acct-note`,
/// which keeps a pane's reading for its account (#1603), agent-state's `session` or
/// review-gate's `session-id` (#1624). None takes an argument: the pane comes in TMUX_PANE.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Call {
    Sub(Verb),
    AcctNote,
    Session,
    SessionId,
}

impl Call {
    fn of(name: &str) -> Option<Call> {
        match name {
            "acct-note" => Some(Call::AcctNote),
            "session" => Some(Call::Session),
            "session-id" => Some(Call::SessionId),
            _ => Verb::of(name).map(Call::Sub),
        }
    }
}

/// The first of the hook's folders in `root`, the state folder's `tmux-cockpit/`, that
/// [`crate::store::present_dir`] refuses, as it words the refusal. The hook writes nothing in a
/// refused `subs/` or `accounts/`, and their readers take nothing from it. `writes/` holds that
/// rule only once #1936 moves its shell writer into the hook. The board puts the line on its
/// footer (#1921). None while each one is private or missing.
pub fn refused_dir(root: &std::path::Path) -> Option<String> {
    let me = crate::store::euid();
    plan::Dir::ALL
        .iter()
        .find_map(|d| crate::store::present_dir(&root.join(d.name()), me).err())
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
                Ok(v) => ends(edge(v)),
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

/// How a verb's work ends: done, or failed with why on stderr.
fn ends(done: Result<(), String>) -> Exit {
    match done {
        Ok(()) => Exit::Done,
        Err(why) => {
            let _ = writeln!(std::io::stderr(), "cockpit-tui: hook: {why}");
            Exit::Failed
        }
    }
}

/// A verb at the edge: stdin and the environment read once, then its work. `session` and
/// `session-id` read and write the pane's options ([`session::run`]), with no state folder and
/// no clock. The others plan their writes and make them in the hook's folders ([`files`]).
fn edge(c: Call) -> Result<(), String> {
    let (max, done): (usize, input::Done) = if matches!(c, Call::Session | Call::SessionId) {
        (session::CAP, session::ids_in)
    } else {
        (input::MAX, input::first_line)
    };
    let payload = input::read(input::stdin(), input::WAIT, max, done);
    let env = env::read();
    match c {
        Call::Session => session::run(&payload, env.pane(), env.config(), true, crate::data::launch()),
        Call::SessionId => session::run(&payload, env.pane(), env.config(), false, crate::data::launch()),
        Call::Sub(v) => {
            files(&env, |_, now| plan::plan(v, &payload, now));
            Ok(())
        }
        Call::AcctNote => {
            files(&env, |root, now| {
                let kept = |n: &str| crate::data::accounts::reading(root, n);
                plan::note(&payload, now, &crate::data::account_at, &kept).into_iter().collect()
            });
            Ok(())
        }
    }
}

/// The writes `ops` plans from the state folder and the clock, made in the hook's folders. No
/// state folder, or a clock before 1970, writes nothing. `acct-note` also asks tmux for the
/// pane's account, by the board's rule ([`crate::data::account_at`]), and then reads that
/// account's file: one it cannot read keeps it from writing. The state folder before it is two
/// variables read, no file.
fn files(env: &env::Env, ops: impl FnOnce(&std::path::Path, u64) -> Vec<plan::Op>) {
    let Some(root) = env.root() else {
        return;
    };
    let Ok(now) = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH) else {
        return;
    };
    apply::apply(&root, &ops(&root, now.as_secs()));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #1750: a verb's failure ends in exit 1, with its reason on stderr: never 0, which reads as
    /// done, and never 2, which Claude Code reads as a block.
    #[test]
    fn a_verbs_failure_exits_1() {
        assert_eq!(ends(Ok(())), Exit::Done);
        assert_eq!(ends(Err("cannot read the environment of claude 8".into())), Exit::Failed);
        assert_eq!(Exit::Failed.code(), 1);
    }
}
