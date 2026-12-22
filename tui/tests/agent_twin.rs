//! #2711: whether a pane runs an agent has two copies, [`runs_agent`] in Rust and [`no_agent`], its
//! tmux format inside the gone guard. Both get the same panes on a real tmux, a private `-L`
//! server, never the user's (AGENTS.md), and must give the same answer for each.
mod fake;

use cockpit_tui::data::{GLOB_FIELD, no_agent, runs_agent};
use std::path::PathBuf;
use std::process::Command;

/// #2711: a pane whose process is named, by `exec -a`, claude (the glob names it), a version
/// (dots or underscores, a leading dash, a path) or a near miss of one, is an agent to
/// [`runs_agent`] on the fields tmux reads exactly when [`no_agent`] reads 0 on the same pane.
/// Real panes, not a literal: tmux takes each name as the pane's command, the path and the
/// leading dash cut by tmux itself before either copy reads it.
#[test]
fn runs_agent_and_its_tmux_twin_no_agent_agree_on_each_pane() {
    let sock = format!("cockpit-agent-twin-{}", std::process::id());
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(&sock);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let d = dir.display().to_string();
    let mut server = fake::Server::new(&sock);
    if !server.start(|c| {
        c.args(["new-session", "-d", "-c", &d, "sleep 300"]);
    }) {
        eprintln!("SKIP: no tmux");
        return;
    }
    let tmux = |args: &[&str]| {
        let out = Command::new("tmux").args(["-L", &sock]).args(args).output().unwrap();
        String::from_utf8_lossy(&out.stdout).trim_end().to_string()
    };
    tmux(&["set-option", "-g", "@cockpit_agents_glob", "|claude|"]);
    let read = format!("{GLOB_FIELD}\t#{{pane_current_command}}\t{}", no_agent());
    for (name, want) in [
        ("claude", true),
        ("2.1.250", true),
        ("2_1_250", true),
        ("-2.1.250", true),
        ("/opt/x/versions/2.1.250", true),
        ("2.1", false),
        ("2.1.x", false),
        ("v2.1.250", false),
        ("bash", false),
    ] {
        let run = "exec -a \"$0\" bash -c 'sleep 300; :'";
        let pane = tmux(&["new-window", "-d", "-P", "-F", "#{pane_id}", "-c", &d, "bash", "-c", run, name]);
        fake::settle(&sock, &pane, "bash", &[name, "-c", "sleep 300; :"]);
        let got = tmux(&["display-message", "-p", "-t", &pane, &read]);
        let [glob, cmd, none] = got.split('\t').collect::<Vec<_>>()[..] else {
            panic!("{name:?}: tmux read {got:?}");
        };
        assert_eq!(
            runs_agent(glob, cmd),
            want,
            "{name:?}: runs_agent of glob {glob:?}, command {cmd:?}"
        );
        assert_eq!(none == "0", want, "{name:?}: no_agent read {none:?}, command {cmd:?}");
    }
    server.stop();
    let _ = std::fs::remove_dir_all(&dir);
}
