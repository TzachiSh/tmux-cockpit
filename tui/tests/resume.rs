//! `cockpit-tui resume running|live|command` (#1691 task 2, #1719, #1796, #1746) on a real tmux, a private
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
            .env("COCKPIT_LOG", self.dir.join("tui.log"))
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
fn running_names_the_pane_that_holds_the_session_and_runs_claude() {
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

/// `live` names each session a claude's pane holds now, once, in the order of its first pane,
/// and none a shell holds: the list #1719 moves `scripts/lib/writes.sh` onto.
#[test]
fn live_names_each_session_a_claudes_pane_holds_once() {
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

/// #2039: SessionEnd leaves the session id on the pane, so a pane whose claude ended holds it
/// while another agent on the list, codex here, runs there. That session runs nowhere: `running`
/// names no pane, and `live` lists no id.
#[test]
fn a_pane_that_holds_the_id_and_runs_another_agent_runs_no_session() {
    let Some(r) = Rig::start("codex") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    r.tmux(&["set-option", "-g", "@cockpit_agents_glob", "|claude|codex|"]);
    r.pane("codex", ID);
    for (args, what) in [(&["running", ID][..], "running"), (&["live"], "live")] {
        let out = r.resume(&r.own(), args);
        assert_eq!(
            (out.status.code(), text(&out.stdout)),
            (Some(0), String::new()),
            "{what}: {}",
            text(&out.stderr)
        );
    }
}

/// #2039: a claude whose name the agent list leaves out, and whose hooks do not mark its pane, is
/// no agent's, so it runs no session, as `agentid::is_claude`'s table has it.
#[test]
fn a_claude_off_the_agent_list_runs_no_session() {
    let Some(r) = Rig::start("offlist") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    r.tmux(&["set-option", "-g", "@cockpit_agents_glob", "|codex|"]);
    r.pane("claude", ID);
    for (args, what) in [(&["running", ID][..], "running"), (&["live"], "live")] {
        let out = r.resume(&r.own(), args);
        assert_eq!(
            (out.status.code(), text(&out.stdout)),
            (Some(0), String::new()),
            "{what}: {}",
            text(&out.stderr)
        );
    }
}

/// #2050: a claude whose name the agent list leaves out is the board's agent all the same once its
/// hooks mark the pane (`@panestate`), so its session runs: `running` names its pane.
#[test]
fn running_names_a_claude_off_the_agent_list_that_its_hooks_mark() {
    let Some(r) = Rig::start("offrun") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    r.tmux(&["set-option", "-g", "@cockpit_agents_glob", "|codex|"]);
    let live = r.pane("claude", ID);
    r.tmux(&["set-option", "-p", "-t", &live, "@panestate", "idle"]);
    let out = r.resume(&r.own(), &["running", ID]);
    assert_eq!(
        (out.status.code(), text(&out.stdout)),
        (Some(0), format!("{live}\n")),
        "{}",
        text(&out.stderr)
    );
}

/// #2050: `live` lists the session of a claude off the agent list that its hooks mark, as
/// `running` names its pane.
#[test]
fn live_names_a_claude_off_the_agent_list_that_its_hooks_mark() {
    let Some(r) = Rig::start("offlive") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    r.tmux(&["set-option", "-g", "@cockpit_agents_glob", "|codex|"]);
    let p = r.pane("claude", ID);
    r.tmux(&["set-option", "-p", "-t", &p, "@panestate", "idle"]);
    let out = r.resume(&r.own(), &["live"]);
    assert_eq!(
        (out.status.code(), text(&out.stdout)),
        (Some(0), format!("{ID}\n")),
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

/// #2066: an empty agent list, as on a server where cockpit.tmux never ran, is no answer either: a
/// claude whose hooks cleared its @panestate would read as no agent, so `running` and `live`
/// refuse, and the refusal says how to fix it.
#[test]
fn with_the_agent_list_empty_running_and_live_refuse() {
    let Some(r) = Rig::start("emptyglob") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    r.pane("claude", ID);
    r.tmux(&["set-option", "-gu", "@cockpit_agents_glob"]);
    let why = "the agent list, @cockpit_agents_glob, is empty: cockpit.tmux sets it, so load the plugin in the tmux config";
    for args in [&["running", ID][..], &["live"]] {
        let out = r.resume(&r.own(), args);
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        assert_eq!(text(&out.stderr), format!("cockpit-tui: resume: {why}\n"));
        assert_eq!(text(&out.stdout), "");
    }
}

/// `resume command` takes a session id, an absolute folder and a pane id, and nothing else. The
/// old forms, with no folder or with no pane (#1746), are usage too. None of these reads tmux. A
/// call it takes, with no tmux to read, says so.
#[test]
fn command_refuses_anything_but_a_session_id_a_folder_and_a_pane() {
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
            .arg("resume")
            .args(args)
            .env("COCKPIT_TMUX", "/nonexistent/zz-tmux")
            .output()
            .unwrap();
        (out.status.code(), text(&out.stdout), text(&out.stderr))
    };
    let usage = "usage: cockpit-tui resume running <session-id> | resume live | resume command <session-id> <folder> <pane>\n";
    for args in [
        &["command", "x; rm", "/w", "%1"][..],
        &["command", ID, "w", "%1"],
        &["command", ID, "", "%1"],
        &["command", ID, "/w", "1"],
        &["command", ID, "/w", "%"],
        &["command", ID, "/w", "%1", "/v"],
        &["command", ID, "/w"],
        &["command", ID],
        &["command"],
        &["running", "x"],
        &["stop", ID],
        &["live", ID],
    ] {
        assert_eq!(run(args), (Some(2), String::new(), usage.to_string()), "{args:?}");
    }
    let unread = "cockpit-tui: resume: cannot read %1: tmux is not reachable\n";
    assert_eq!(run(&["command", ID, "/w", "%1"]), (Some(1), String::new(), unread.to_string()));
}

/// #1796, #1746: `resume command <id> <folder> <pane>` prints what a new pane runs to resume the
/// session in that folder: `/bin/sh` enters it, or shows the message and runs nothing, then
/// claude starts under the account the pane's hooks recorded, read with the session id. The
/// message drops the control character and doubles the `#` that the folder holds. The claude is
/// `COCKPIT_CLAUDE` when set, as `accounts start` and a restore run it. It refuses a pane that no
/// longer holds the id, one whose dir the hooks did not see, and one tmux does not have, which
/// `display-message` reads with every field empty.
#[test]
fn command_resumes_under_the_account_the_pane_recorded_in_a_line_that_enters_the_folder() {
    let Some(r) = Rig::start("command") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    for d in [".claude", ".claude-2"] {
        std::fs::create_dir_all(r.dir.join(d)).unwrap();
    }
    let p = r.pane("zsh", ID);
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
            .arg("resume")
            .args(args)
            .env("COCKPIT_TMUX", r.own())
            .env("HOME", &r.dir)
            .env("XDG_STATE_HOME", r.dir.join("state"))
            .env_remove("COCKPIT_CLAUDE")
            .env_remove("TMUX")
            .output()
            .unwrap();
        (out.status.code(), text(&out.stdout), text(&out.stderr))
    };
    let q = |s: &str| format!("'{}'", s.replace('\'', r"'\''"));
    let guard = r#"cd -- "$1" 2>/dev/null || { [ -z "$2" ] || tmux display-message -d 0 -l "$2"; exit 1; }; shift 2; exec "$@""#;
    let folder = "/w/a b'c #x\u{7}";
    let why = "cockpit: not resumed: /w/a b'c ##x is gone or can't be entered";
    let head = format!("exec /bin/sh -c {} sh {} {} env ", q(guard), q(folder), q(why));
    let (code, line, err) = run(&["command", ID, folder, &p]);
    // #2612: Anthropic profiles from the empty folder under the state folder
    let none = q(&format!(
        "ANTHROPIC_CONFIG_DIR={}/state/tmux-cockpit/anthropic-none",
        r.dir.display()
    ));
    let main = format!(" -u CLAUDE_CONFIG_DIR {none} 'claude' --resume {}\n", q(ID));
    assert!(
        code == Some(0) && err.is_empty() && line.starts_with(&head) && line.ends_with(&main),
        "{line}{err}"
    );
    let two = r.dir.join(".claude-2").display().to_string();
    r.tmux(&["set-option", "-p", "-t", &p, "@cockpit_cfg", &two]);
    let (code, line, err) = run(&["command", ID, folder, &p]);
    let set = format!(" {} {none} 'claude' --resume {}\n", q(&format!("CLAUDE_CONFIG_DIR={two}")), q(ID));
    assert!(
        code == Some(0) && err.is_empty() && line.starts_with(&head) && line.ends_with(&set),
        "{line}{err}"
    );
    let mine = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["resume", "command", ID, "/w", &p])
        .env("COCKPIT_TMUX", r.own())
        .env("HOME", &r.dir)
        .env("XDG_STATE_HOME", r.dir.join("state"))
        .env("COCKPIT_CLAUDE", "/o p/zz-claude")
        .env_remove("TMUX")
        .output()
        .unwrap();
    let named = format!(" '/o p/zz-claude' --resume {}\n", q(ID));
    assert!(text(&mine.stdout).ends_with(&named), "{}", text(&mine.stdout));
    let refused = |why: &str| (Some(1), String::new(), format!("cockpit-tui: resume: {why}\n"));
    r.tmux(&["set-option", "-p", "-t", &p, "@cockpit_cfg_unseen", "1"]);
    assert_eq!(run(&["command", ID, "/w", &p]), refused("account unknown"));
    r.tmux(&[
        "set-option",
        "-p",
        "-t",
        &p,
        "@cockpit_session",
        "1b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b6c",
    ]);
    assert_eq!(
        run(&["command", ID, "/w", &p]),
        refused(&format!("the pane no longer holds session {ID}"))
    );
    assert_eq!(run(&["command", ID, "/w", "%999999"]), refused("%999999 is gone"));
}

/// #2612: `resume command` prints no line while the state folder's anthropic-none holds a file, as
/// the claude it resumes would read Anthropic profiles from there. It exits 1 and says why.
#[test]
fn command_refuses_when_anthropic_none_holds_a_file() {
    use std::os::unix::fs::DirBuilderExt;
    let Some(r) = Rig::start("none") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    std::fs::create_dir_all(r.dir.join(".claude")).unwrap();
    let none = r.dir.join("state/tmux-cockpit/anthropic-none");
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&none).unwrap();
    std::fs::write(none.join("planted"), "").unwrap();
    let p = r.pane("zsh", ID);
    let out = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["resume", "command", ID, "/w", &p])
        .env("COCKPIT_TMUX", r.own())
        .env("HOME", &r.dir)
        .env("XDG_STATE_HOME", r.dir.join("state"))
        .env_remove("COCKPIT_CLAUDE")
        .env_remove("TMUX")
        .output()
        .unwrap();
    let why = format!(
        "cockpit-tui: resume: {} is not empty, so an Anthropic profile could be read from it\n",
        none.display()
    );
    assert_eq!(
        (out.status.code(), text(&out.stdout), text(&out.stderr)),
        (Some(1), String::new(), why)
    );
}

/// A stdout that takes no write, `/dev/full`: the line is not printed, so the exit is 1 and
/// stderr names why. A closed stdout would not do, as Rust's stdout takes EBADF as written.
#[test]
fn command_says_when_it_cannot_print() {
    let Ok(full) = std::fs::OpenOptions::new().write(true).open("/dev/full") else {
        eprintln!("SKIP: no /dev/full");
        return;
    };
    let Some(r) = Rig::start("full") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    std::fs::create_dir_all(r.dir.join(".claude")).unwrap();
    let p = r.pane("zsh", ID);
    let out = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["resume", "command", ID, "/w", &p])
        .env("COCKPIT_TMUX", r.own())
        .env("HOME", &r.dir)
        .env("XDG_STATE_HOME", r.dir.join("state"))
        .env_remove("TMUX")
        .stdout(full)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let why = text(&out.stderr);
    assert!(why.starts_with("cockpit-tui: resume: cannot print: "), "{why}");
}

/// #2718: `resume` through a stand-in tmux that hands every call to the rig's server, but cuts
/// the row that holds `ID` in each of its first `cuts` pane listings as tmux's format time limit
/// does: the row stops after its second field. Its exit, stdout, stderr and how many listings it
/// made.
fn cut_resume(r: &Rig, cuts: u32, args: &[&str]) -> (Option<i32>, String, String, usize) {
    let stub = r.dir.join("cut-tmux");
    let d = r.dir.display();
    let s = &r.sock;
    fake::stub_tmux(
        &stub,
        &format!(
            "case \"$1\" in\n\
             list-panes) n=$(($(cat '{d}/n' 2>/dev/null || echo 0) + 1)); echo \"$n\" > '{d}/n'\n\
             if [ \"$n\" -le {cuts} ]; then\n\
             tmux -L '{s}' -u \"$@\" | awk -v id='{ID}' 'index($0, id) {{ split($0, f, \"\\037\"); printf \"%s\\037%s\\037\\n\", f[1], f[2]; next }} {{ print }}'\n\
             exit 0\n\
             fi ;;\n\
             esac\n\
             exec tmux -L '{s}' -u \"$@\"\n"
        ),
    );
    let _ = std::fs::remove_file(r.dir.join("n"));
    let out = r.resume(&stub.display().to_string(), args);
    let n = std::fs::read_to_string(r.dir.join("n")).unwrap_or_default();
    (
        out.status.code(),
        text(&out.stdout),
        text(&out.stderr),
        n.trim().parse().unwrap_or(0),
    )
}

/// #2718: a listing whose row for the session tmux's time limit cut is read again, and `running`
/// names the claude's pane. Before, the cut row was left out, and a session that runs read as
/// none: the board's `o` and a layout restore would resume a second copy of it. The cut writes
/// one line in the log, with the check's label (#2699).
#[test]
fn a_listing_cut_once_is_read_again_and_running_names_the_pane() {
    let Some(r) = Rig::start("cutonce") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let live = r.pane("claude", ID);
    assert_eq!(
        cut_resume(&r, 1, &["running", ID]),
        (Some(0), format!("{live}\n"), String::new(), 2)
    );
    let logged = std::fs::read_to_string(r.dir.join("tui.log")).unwrap_or_default();
    let cuts: Vec<&str> = logged
        .lines()
        .filter_map(|l| l.split_once(' ').map(|(_, t)| t))
        .filter(|t| t.starts_with("tmux cut "))
        .collect();
    assert_eq!(cuts, ["tmux cut resume check -, try 1 of 3"], "{logged}");
}

/// #2718: a listing cut at each of its three reads is no answer, so `running` and `live` refuse,
/// and the line says to run it again. Before, both said the session ran nowhere.
#[test]
fn a_listing_cut_at_each_read_makes_running_and_live_refuse() {
    let Some(r) = Rig::start("cutthrice") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    r.pane("claude", ID);
    let why = "cockpit-tui: resume: tmux cut the pane listing three times: run it again\n";
    for args in [&["running", ID][..], &["live"]] {
        assert_eq!(cut_resume(&r, 3, args), (Some(1), String::new(), why.to_string(), 3), "{args:?}");
    }
}
