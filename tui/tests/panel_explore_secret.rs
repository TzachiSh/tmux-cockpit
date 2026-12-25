//! #966: a read dir's name goes into the system prompt (`Profile::where_note`)
//! and to `--add-dir` whole, and a redacted name would name no folder. So a
//! folder that `redact::redact_clean` would hide part of is never read: `^R`
//! refuses it and the write runs on the screen alone, an Ask on a repo under
//! it is refused, and no claude starts on it. Each line names the folder as
//! redacted. Every key here is made up.
mod fake;

use cockpit_tui::panel::request::{Call, Effort, Fail, Profile, Request};

use std::path::PathBuf;
use std::time::Duration;

/// What the refusal says after the folder's redacted name.
const WHY: &str = concat!(
    "holds what looks like a secret, and the call would send its name; ",
    "rename the folder to read it"
);

/// A made-up key as a folder's whole name.
const PLAIN: &str = "/u/deploy-sk-ant-MADEUPFAKEFAKE00";

/// The refusal for a folder shown as `shown`.
fn refusal(shown: &str) -> String {
    format!("{shown:?} {WHY}")
}

// ------------------------------------------------------------- the check

// ------------------------------------------------------------- a write

// ------------------------------------------------------------- the call

/// The check `start` runs: whatever profile names such a folder (a resumed
/// Ask's), no claude starts. The fake leaves a file when it runs.
#[test]
fn no_claude_starts_on_a_secret_read_dir() {
    let name = format!("cockpit-966-call-{}", std::process::id());
    let d = fake::Scratch::fresh(std::env::temp_dir().join(name));
    let claude = d.join("claude");
    fake::write_exec(&claude, &format!("#!/bin/sh\n: > '{}'\necho ok\n", d.join("ran").display()));
    let call = Call {
        claude: claude.display().to_string(),
        timeout: Duration::from_secs(30),
        dir: Some(d.join("cache")),
        effort: Effort::Medium,
    };
    let p = Profile::read_only(PathBuf::from(PLAIN), true, 0.25, Duration::from_secs(30));
    // a refusal is sent before spawn_with returns, so the first poll holds it
    let mut req = Request::spawn_with(&call, &p, "SYS", "p", "default");
    assert_eq!(req.poll(), Some(Err(Fail::Failed(refusal("/u/deploy-[hidden]")))));
    assert!(!d.join("ran").exists(), "a claude ran");
}

// ------------------------------------------------------------- an Ask
