//! The one second copy of the state tail (#2112, Q10 of the S3 plan): scripts/agent-state builds
//! the guarded call for the hook verbs and the requests, and the poller's comes from
//! [`cockpit_tui::panestate`]. Until S3 moves the last verb, this row holds the two equal: the formats,
//! their stamp, the sums and the board wake, byte for byte. S3h deletes the shell copy and this row
//! together.
mod fake;

use cockpit_tui::panestate::{stamp, tail};
use std::path::Path;
use std::process::{Command, Stdio};

/// agent-state for each state verb, on pane %1 with stdin from /dev/null and no TMUX_PANE, so no
/// gate runs and no own pane part is built, through a stand-in tmux that logs each argument on a
/// line and ends each call with a line of its own. The last argument of each verb's call, the
/// guarded body in tmux's double quotes, ends with the core's tail, and its formats' write names
/// the core's stamp.
#[test]
fn the_shell_tail_is_the_cores_byte_for_byte() {
    let s = fake::Scratch::fresh(Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("panestate-pin-{}", std::process::id())));
    let d = s.display().to_string();
    fake::stub_tmux(
        &s.join("tmux"),
        &format!("for a in \"$@\"; do printf '%s\\n' \"$a\" >> {d}/calls; done\nprintf 'END\\n' >> {d}/calls\n"),
    );
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../scripts/agent-state");
    let path = format!("{d}:{}", std::env::var("PATH").unwrap_or_default());
    let want = format!("{}\"", tail("%1"));
    let v = format!("set-option -g @cockpit_fmt_v {} }}", stamp());
    for verb in ["running", "needs-input", "error", "done", "off"] {
        let _ = std::fs::remove_file(s.join("calls"));
        let st = Command::new(&script)
            .args([verb, "%1"])
            .env("PATH", &path)
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .env_remove("TMUX_COCKPIT_DIR")
            .env_remove("CLAUDE_CODE_SESSION_KIND")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(st.success(), "agent-state {verb}: {st}");
        let calls = std::fs::read_to_string(s.join("calls")).unwrap_or_default();
        let last = calls.lines().take_while(|l| *l != "END").last().unwrap_or_default();
        assert!(
            last.ends_with(&want),
            "agent-state {verb}'s tail is not the core's:\n{last}\n{want}"
        );
        assert!(
            last.contains(&v),
            "agent-state {verb}'s stamp is not the core's {}:\n{last}",
            stamp()
        );
    }
}
