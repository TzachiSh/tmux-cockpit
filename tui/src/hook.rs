//! The Claude Code hooks' verbs (epic #1618). Step 2 (#1621) makes `scripts/agent-state` and
//! `scripts/agent-context` thin `/bin/sh` entries, and each verb that moves here will be called
//! as `cockpit-tui hook --abi <N> <verb> [args]`. No verb has moved yet (#1620): every verb is
//! refused, and `--abi` is what the config load asks.
//!
//! The exit set is closed: 0, 1 or 3, never 2. Claude Code reads a hook's exit 2 as a block on
//! PreToolUse, UserPromptSubmit and Stop (<https://code.claude.com/docs/en/hooks>, "Exit code 2
//! behavior per event"). Step 2's entry will drop this binary's stdout and exit 0 whatever it
//! gets, and this side never offers it a 2. Nothing goes to stdout but `--abi`'s number.
use std::io::Write;

/// The hook ABI: the number the thin entries and this binary agree on. `HOOK_ABI` in
/// `scripts/lib/tui.sh` holds the same number, and a run.sh row pins the two. A change to how a
/// verb is called, its arguments or what it writes raises both in one PR.
pub const ABI: u32 = 1;

/// How a `hook` run ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    /// The work is done.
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

/// `cockpit-tui hook <args>`, writing to stdout.
pub fn main(args: &[String]) -> i32 {
    run(args, &mut std::io::stdout().lock()).code()
}

/// `--abi` writes [`ABI`] and a newline to `out`. `--abi <N> <verb> [args]` is refused when N is
/// not [`ABI`], and for now for every verb, since none has moved here yet. Each refusal says why
/// on stderr, and a failed stderr write changes nothing.
pub fn run(args: &[String], out: &mut impl Write) -> Exit {
    match args {
        [a] if a == "--abi" => match writeln!(out, "{ABI}").and_then(|()| out.flush()) {
            Ok(()) => Exit::Done,
            Err(_) => Exit::Failed,
        },
        [a, n, verb, ..] if a == "--abi" => {
            let why = if n.parse::<u32>().ok() == Some(ABI) {
                format!("no verb {verb} in this binary")
            } else {
                format!("hook ABI {n} asked, this binary's is {ABI}")
            };
            let _ = writeln!(std::io::stderr(), "cockpit-tui: hook: {why}");
            Exit::Refused
        }
        _ => {
            let _ = writeln!(
                std::io::stderr(),
                "cockpit-tui: hook: use hook --abi, or hook --abi <N> <verb> [args]"
            );
            Exit::Refused
        }
    }
}
