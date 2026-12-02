//! `cockpit-tui resume running|live|command` (#1691 task 2, #1719, #1796) on a real tmux, a private
//! `-L` server, never the user's: the binary reads the server through `COCKPIT_TMUX`.
mod fake;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const ID: &str = "0b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b6c";

struct Rig {
    sock: String,
    dir: PathBuf,
    /// killed with its socket before the folder goes
    server: fake::Server,
}

impl Rig {
    /// Its own socket and folder per test: the tests of this binary run at once.
    fn start(tag: &str) -> Option<Rig> {
        fake::fixed_env();
        let sock = format!("cockpit-resume-{tag}-{}", std::process::id());
        let dir = std::env::temp_dir().join(&sock);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).ok()?;
        let dir = dir.canonicalize().ok()?;
        let mut r = Rig {
            server: fake::Server::new(&sock),
            sock,
            dir,
        };
        let d = r.dir.clone();
        let ok = r.server.start(|c| {
            c.args(["new-session", "-d", "-s", "t", "-c"]).arg(&d).arg("sleep 300");
        });
        // the agent list cockpit.tmux sets
        ok.then(|| r.tmux(&["set-option", "-g", "@cockpit_agents_glob", "|claude|"]));
        ok.then_some(r)
    }

    fn tmux(&self, args: &[&str]) -> String {
        let out = Command::new("tmux").args(["-L", &self.sock]).args(args).output().unwrap();
        String::from_utf8_lossy(&out.stdout).trim_end().to_string()
    }

    /// A new window running a copy of bash named `name`, so tmux reports that name, holding
    /// `@cockpit_session` `id`; waited for until its process runs so.
    fn pane(&self, name: &str, id: &str) -> String {
        let bin = self.dir.join(name);
        fake::copy_exec(Path::new("/bin/bash"), &bin);
        // exec: a default shell that is dash forks the last command instead (#895)
        let cmd = format!("exec {} -c 'sleep 300; :'", bin.display());
        let d = self.dir.display().to_string();
        let pane = self.tmux(&["new-window", "-d", "-P", "-F", "#{pane_id}", "-t", "t:", "-c", &d, &cmd]);
        let argv = fake::started(&bin);
        fake::settle(&self.sock, &pane, name, &argv.iter().map(String::as_str).collect::<Vec<_>>());
        self.tmux(&["set-option", "-p", "-t", &pane, "@cockpit_session", id]);
        pane
    }

    fn resume(&self, tmux: &str, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
            .arg("resume")
            .args(args)
            .env("COCKPIT_TMUX", tmux)
            .env_remove("TMUX")
            .output()
            .unwrap()
    }

    fn own(&self) -> String {
        format!("tmux -L {}", self.sock)
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.server.stop();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// A pane that holds the id and runs claude is the copy that runs; one that holds it under a
/// shell, or a claude that holds another id, is not.
#[test]
fn running_names_the_pane_that_holds_the_session_and_runs_an_agent() {
    let Some(r) = Rig::start("running") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let other = "1b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b6c";
    r.pane("bash", ID);
    r.pane("claude", other);
    let out = r.resume(&r.own(), &["running", ID]);
    assert_eq!(
        (out.status.code(), text(&out.stdout)),
        (Some(0), String::new()),
        "{}",
        text(&out.stderr)
    );
    let live = r.pane("claude", ID);
    let out = r.resume(&r.own(), &["running", ID]);
    assert_eq!(
        (out.status.code(), text(&out.stdout)),
        (Some(0), format!("{live}\n")),
        "{}",
        text(&out.stderr)
    );
}

/// `live` names each session an agent's pane holds now, once, in the order of its first pane,
/// and none a shell holds: the list #1719 moves `scripts/lib/writes.sh` onto.
#[test]
fn live_names_each_session_an_agents_pane_holds_once() {
    let Some(r) = Rig::start("live") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let other = "1b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b6c";
    r.pane("bash", ID);
    let out = r.resume(&r.own(), &["live"]);
    assert_eq!(
        (out.status.code(), text(&out.stdout)),
        (Some(0), String::new()),
        "{}",
        text(&out.stderr)
    );
    r.pane("claude", other);
    r.pane("claude", ID);
    r.pane("claude", other);
    let out = r.resume(&r.own(), &["live"]);
    assert_eq!(
        (out.status.code(), text(&out.stdout)),
        (Some(0), format!("{other}\n{ID}\n")),
        "{}",
        text(&out.stderr)
    );
}

/// With the panes or the agent list unread there is no answer, and a claude would read as no
/// agent, so `running` and `live` refuse rather than answer "not running". The stub hands the
/// rest on to the rig's server, with the `-u` [`fake::stub_tmux`] took off.
#[test]
fn with_tmux_or_the_agent_list_unread_running_and_live_refuse() {
    let Some(r) = Rig::start("noglob") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    r.pane("claude", ID);
    let real = format!("tmux -L {}", r.sock);
    let rows = [
        (
            "*@cockpit_agents_glob*",
            "tmux did not answer the read of the agent list, @cockpit_agents_glob",
        ),
        ("*list-panes*", "tmux is not reachable"),
    ];
    for (fails, why) in rows {
        let stub = r.dir.join("tmux-stub");
        fake::stub_tmux(&stub, &format!("case \"$*\" in {fails}) exit 1 ;; esac\nexec {real} -u \"$@\"\n"));
        for args in [&["running", ID][..], &["live"]] {
            let out = r.resume(&stub.display().to_string(), args);
            assert_eq!(out.status.code(), Some(1), "{fails} {args:?}");
            assert_eq!(text(&out.stderr), format!("cockpit-tui: resume: {why}\n"));
            assert_eq!(text(&out.stdout), "");
        }
    }
}

#[test]
fn command_prints_the_resume_of_a_session_id_and_refuses_anything_else() {
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
            .arg("resume")
            .args(args)
            .output()
            .unwrap();
        (out.status.code(), text(&out.stdout), text(&out.stderr))
    };
    let (code, said, _) = run(&["command", ID, "/w"]);
    assert_eq!(
        (code, said.as_str()),
        (
            Some(0),
            concat!(
                r#"exec /bin/sh -c 'cd -- "$1" 2>/dev/null || { [ -z "$2" ] || tmux display-message -d 0 -l "$2"; exit 1; }; shift 2; exec "$@"'"#,
                r" sh '/w' 'cockpit: not resumed: /w is gone or can'\''t be entered'",
                " claude --resume '0b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b6c'\n"
            )
        )
    );
    let usage = "usage: cockpit-tui resume running <session-id> | resume live | resume command <session-id> <folder>\n";
    for args in [
        &["command", "x; rm"][..],
        &["running", "x"],
        &["command"],
        &["stop", ID],
        &["live", ID],
    ] {
        assert_eq!(run(args), (Some(2), String::new(), usage.to_string()), "{args:?}");
    }
}

/// #1796: `resume command <id> <folder>` prints what a pane runs to resume the session in that
/// folder: `/bin/sh` enters it, or shows the message and runs nothing. The message drops the
/// control character and doubles the `#` that the folder holds. An id that is no session id, a
/// folder that is not absolute, an argument too many, and the old form with no folder (#1796) are
/// usage.
#[test]
fn command_with_a_folder_prints_a_line_that_enters_it_first() {
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
            .arg("resume")
            .args(args)
            .output()
            .unwrap();
        (out.status.code(), text(&out.stdout), text(&out.stderr))
    };
    let q = |s: &str| format!("'{}'", s.replace('\'', r"'\''"));
    let guard = r#"cd -- "$1" 2>/dev/null || { [ -z "$2" ] || tmux display-message -d 0 -l "$2"; exit 1; }; shift 2; exec "$@""#;
    let folder = "/w/a b'c #x\u{7}";
    let why = "cockpit: not resumed: /w/a b'c ##x is gone or can't be entered";
    let want = format!(
        "exec /bin/sh -c {} sh {} {} claude --resume {}\n",
        q(guard),
        q(folder),
        q(why),
        q(ID)
    );
    assert_eq!(run(&["command", ID, folder]), (Some(0), want, String::new()));
    let usage = "usage: cockpit-tui resume running <session-id> | resume live | resume command <session-id> <folder>\n";
    for args in [
        &["command", "x; rm", "/w"][..],
        &["command", ID, "w"],
        &["command", ID, ""],
        &["command", ID, "/w", "/v"],
        &["command", ID],
    ] {
        assert_eq!(run(args), (Some(2), String::new(), usage.to_string()), "{args:?}");
    }
}

/// A stdout that takes no write, `/dev/full`: the line is not printed, so the exit is 1 and
/// stderr names why. A closed stdout would not do, as Rust's stdout takes EBADF as written.
#[test]
fn command_says_when_it_cannot_print() {
    let Ok(full) = std::fs::OpenOptions::new().write(true).open("/dev/full") else {
        eprintln!("SKIP: no /dev/full");
        return;
    };
    let out = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["resume", "command", ID, "/w"])
        .stdout(full)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let why = text(&out.stderr);
    assert!(why.starts_with("cockpit-tui: resume: cannot print: "), "{why}");
}
