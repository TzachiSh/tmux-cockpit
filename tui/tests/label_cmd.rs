//! #1407: `cockpit-tui label %N` on a real tmux, a private `-L` server, never the user's
//! (AGENTS.md): how a message names a pane, `session:window · name`, for the shell's
//! `label_ask`: an agent's pane by its session name, any other by its window name (#2116). A
//! pane that is gone exits 1 with nothing printed, a usage error exits 2, and a pane while tmux
//! does not answer the read of the agent list exits 3, which says nothing about the pane.
mod fake;

use std::path::PathBuf;
use std::process::Command;

struct Rig {
    sock: String,
    dir: PathBuf,
    /// killed with its socket before the folder goes
    server: fake::Server,
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.server.stop();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Rig {
    /// `None` where tmux is not there to run. Session `t`, its first window `w`.
    fn new(tag: &str) -> Option<Rig> {
        let sock = format!("cockpit-label-{tag}-{}", std::process::id());
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(&sock);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dir = dir.canonicalize().unwrap();
        // built first, so a start that fails or panics still removes the folder
        let mut r = Rig {
            server: fake::Server::new(&sock),
            sock,
            dir,
        };
        let d = r.dir.display().to_string();
        let started = r.server.start(|c| {
            c.args(["new-session", "-d", "-s", "t", "-n", "w", "-c", &d, "sleep 300"]);
        });
        started.then_some(r)
    }

    fn tmux(&self, args: &[&str]) -> String {
        let out = Command::new("tmux").args(["-L", &self.sock]).args(args).output().unwrap();
        String::from_utf8_lossy(&out.stdout).trim_end().to_string()
    }

    /// A new pane in a window of its own, named `name`: a name given turns the window's
    /// automatic-rename off, so it stays.
    fn pane(&self, name: &str) -> String {
        let d = self.dir.display().to_string();
        self.tmux(&["new-window", "-d", "-P", "-F", "#{pane_id}", "-n", name, "-c", &d, "sleep 300"])
    }

    /// `cockpit-tui label <args...>`: its exit code, stdout and stderr.
    fn run(&self, args: &[&str]) -> (Option<i32>, String, String) {
        self.run_on(&format!("tmux -L {}", self.sock), args)
    }

    /// [`Rig::run`] with `tmux` as COCKPIT_TMUX.
    fn run_on(&self, tmux: &str, args: &[&str]) -> (Option<i32>, String, String) {
        let s = self.dir.display();
        let o = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
            .arg("label")
            .args(args)
            .env("COCKPIT_TMUX", tmux)
            .env("HOME", s.to_string())
            .env("CLAUDE_CONFIG_DIR", format!("{s}/.claude"))
            .env("COCKPIT_READONLY", "1")
            .env("XDG_STATE_HOME", format!("{s}/state"))
            .env_remove("COCKPIT_LOG")
            .env_remove("XDG_CACHE_HOME")
            .output()
            .unwrap();
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        (o.status.code(), text(&o.stdout), text(&o.stderr))
    }
}

#[test]
fn label_prints_an_agents_session_name_and_any_other_panes_window() {
    let Some(r) = Rig::new("any") else {
        eprintln!("SKIP: no tmux");
        return;
    };
    // #2116: the plugin's shared formats, the real file, loaded without the bar: the board reads an
    // agent's name off them, and a pane that is no agent's keeps its window's name under them
    r.tmux(&["set", "-g", "@cockpit_statusbar", "off"]);
    r.tmux(&["source-file", concat!(env!("CARGO_MANIFEST_DIR"), "/../scripts/lib/statusbar.conf")]);
    // a pane running sleep, no agent's: its window name
    let a = r.pane("win");
    let (code, out, err) = r.run(&[&a]);
    assert_eq!((code, out.as_str()), (Some(0), "t:1 · win\n"), "{err}");
    // #2116: an @cockpit_title left on it by a session that ended does not name it, as on its tab
    r.tmux(&["set-option", "-p", "-t", &a, "@cockpit_title", "fix the tests"]);
    let (code, out, err) = r.run(&[&a]);
    assert_eq!((code, out.as_str()), (Some(0), "t:1 · win\n"), "{err}");
    // a pane the hooks marked is an agent's, named by its session, as on the board
    let b = r.pane("agent");
    r.tmux(&["set-option", "-p", "-t", &b, "@panestate", "running"]);
    r.tmux(&["set-option", "-p", "-t", &b, "@cockpit_title", "fix the tests"]);
    let (code, out, err) = r.run(&[&b]);
    assert_eq!((code, out.as_str()), (Some(0), "t:2 · fix the tests\n"), "{err}");
    // the first window's pane, in another window: each pane by its own place
    let first = r.tmux(&["display-message", "-p", "-t", "t:0", "#{pane_id}"]);
    let (code, out, err) = r.run(&[&first]);
    assert_eq!((code, out.as_str()), (Some(0), "t:0 · w\n"), "{err}");
}

/// #2116: the agent test needs the agent list, `@cockpit_agents_glob`. A tmux that answers every
/// read but that one leaves a claude its hooks have not marked unnamed as an agent, and `label`
/// exits 3 with nothing printed rather than name the agent by its window. Not 1, a pane tmux does
/// not answer for: this pane answered.
#[test]
fn label_exits_3_when_the_agent_list_is_unread() {
    let Some(r) = Rig::new("list") else {
        eprintln!("SKIP: no tmux");
        return;
    };
    r.tmux(&["set", "-g", "@cockpit_statusbar", "off"]);
    r.tmux(&["source-file", concat!(env!("CARGO_MANIFEST_DIR"), "/../scripts/lib/statusbar.conf")]);
    r.tmux(&["set", "-g", "@cockpit_agents_glob", "|claude|"]);
    // an agent by its command alone, as before its first hook
    let (a, argv) = fake::held_pane(&r.sock, &r.dir, "claude");
    fake::settle(&r.sock, &a, "claude", &argv.iter().map(String::as_str).collect::<Vec<_>>());
    let folder = r.dir.file_name().unwrap().to_string_lossy().into_owned();
    let (code, out, err) = r.run(&[&a]);
    assert_eq!((code, out), (Some(0), format!("t:1 · {folder}\n")), "{err}");
    let stub = r.dir.join("tmux-no-list");
    let read = "show-option -gqv @cockpit_agents_glob";
    fake::stub_tmux(
        &stub,
        &format!("[ \"$*\" = '{read}' ] && exit 1\nexec tmux -L {} -u \"$@\"\n", r.sock),
    );
    let (code, out, err) = r.run_on(&stub.display().to_string(), &[&a]);
    assert_eq!((code, out.as_str()), (Some(3), ""), "{err}");
}

#[test]
fn label_exits_1_for_no_pane_and_2_for_a_bad_id() {
    let Some(r) = Rig::new("bad") else {
        eprintln!("SKIP: no tmux");
        return;
    };
    let (code, out, err) = r.run(&["%99999"]);
    assert_eq!((code, out.as_str()), (Some(1), ""), "a pane that is gone: {err}");
    let bad: [&[&str]; 6] = [&[], &[""], &["x"], &["%"], &["3"], &["%3", "%4"]];
    for args in bad {
        let (code, out, err) = r.run(args);
        assert_eq!((code, out.as_str()), (Some(2), ""), "{args:?}: {err}");
        assert!(err.contains("label needs one pane id like %3"), "{args:?}: {err}");
    }
}
