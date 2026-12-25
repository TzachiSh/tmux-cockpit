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

/// #2860: a claude a restore just started with `--resume <id>`, whose SessionStart hook has not
/// marked its pane yet, runs that conversation: `running` names its pane, as for a marked one, so
/// the board's `o` says it runs already and resumes it nowhere else, and `live` lists it. The
/// stand-in is a copy of bash named claude, whose `-c` reads as claude's `--continue` and whose
/// script as a prompt.
#[test]
fn running_names_a_claude_its_hook_has_not_marked_by_its_resume_flag() {
    let Some(r) = Rig::start("unmarked") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let bin = r.dir.join("claude");
    fake::copy_exec(Path::new("/bin/bash"), &bin);
    let (b, d) = (bin.display().to_string(), r.dir.display().to_string());
    let cmd = format!("exec {b} -c 'sleep 300; :' claude --resume {ID}");
    let pane = r.tmux(&["new-window", "-d", "-P", "-F", "#{pane_id}", "-t", "t:", "-c", &d, &cmd]);
    fake::settle(&r.sock, &pane, "claude", &[&b, "-c", "sleep 300; :", "claude", "--resume", ID]);
    for (args, want) in [(&["running", ID][..], format!("{pane}\n")), (&["live"], format!("{ID}\n"))] {
        let out = r.resume(&r.own(), args);
        assert_eq!(
            (out.status.code(), text(&out.stdout)),
            (Some(0), want),
            "{args:?}: {}",
            text(&out.stderr)
        );
    }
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
    let usage = "usage: cockpit-tui resume running <session-id> | resume live | resume command <session-id> <folder> <pane> | resume restart %N [--seen <pid>/<session-id>] [--yes[=text|=background|=dropped]...]\n";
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

/// The awk that cuts a row as tmux's format time limit does: the row stops after its second field.
const CUT: &str = "split($0, f, \"\\037\"); printf \"%s\\037%s\\037\\n\", f[1], f[2]";

/// The awk that drops a row's last field before its end, the pid: the row keeps its end, so the
/// listing reads whole, and the row, one field short, does not parse (#2860).
const DROP: &str = "n = split($0, f, \"\\037\"); for (i = 1; i < n - 1; i++) printf \"%s\\037\", f[i]; print f[n]";

/// #2718: `resume` through a stand-in tmux that hands every call to the rig's server, but edits
/// the row that holds `ID` in each of its first `cuts` pane listings with the awk `row`, [`CUT`]
/// or [`DROP`]. Its exit, stdout, stderr and how many listings it made.
fn cut_resume(r: &Rig, cuts: u32, row: &str, args: &[&str]) -> (Option<i32>, String, String, usize) {
    let stub = r.dir.join("cut-tmux");
    let d = r.dir.display();
    let s = &r.sock;
    fake::stub_tmux(
        &stub,
        &format!(
            "case \"$1\" in\n\
             list-panes) n=$(($(cat '{d}/n' 2>/dev/null || echo 0) + 1)); echo \"$n\" > '{d}/n'\n\
             if [ \"$n\" -le {cuts} ]; then\n\
             tmux -L '{s}' -u \"$@\" | awk -v id='{ID}' 'index($0, id) {{ {row}; next }} {{ print }}'\n\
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
/// one line in the log, with the label of the layout read it shares (#2699, #2860).
#[test]
fn a_listing_cut_once_is_read_again_and_running_names_the_pane() {
    let Some(r) = Rig::start("cutonce") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let live = r.pane("claude", ID);
    assert_eq!(
        cut_resume(&r, 1, CUT, &["running", ID]),
        (Some(0), format!("{live}\n"), String::new(), 2)
    );
    let logged = std::fs::read_to_string(r.dir.join("tui.log")).unwrap_or_default();
    let cuts: Vec<&str> = logged
        .lines()
        .filter_map(|l| l.split_once(' ').map(|(_, t)| t))
        .filter(|t| t.starts_with("tmux cut "))
        .collect();
    assert_eq!(cuts, ["tmux cut layout listing -, try 1 of 3"], "{logged}");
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
        assert_eq!(
            cut_resume(&r, 3, CUT, args),
            (Some(1), String::new(), why.to_string(), 3),
            "{args:?}"
        );
    }
}

/// #2860: a listing whose row for the session does not parse, one field short but with its end,
/// is read once, and `running` and `live` refuse: that pane may run the session. Before, the row
/// was left out, and a session that runs read as none.
#[test]
fn a_listing_that_left_a_row_out_makes_running_and_live_refuse() {
    let Some(r) = Rig::start("leftout") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    r.pane("claude", ID);
    let why = "cockpit-tui: resume: the pane listing left out 1 pane whose row did not parse: what runs cannot be told\n";
    for args in [&["running", ID][..], &["live"]] {
        assert_eq!(
            cut_resume(&r, 3, DROP, args),
            (Some(1), String::new(), why.to_string(), 1),
            "{args:?}"
        );
    }
}

/// #2671: a pane for `resume restart`: a copy of bash named claude running a script, so its argv
/// holds no flag a save would refuse, with the session `id`, the hooks' done, the account
/// `.claude-2` under the rig's folder (its HOME in [`Rig::restart`]) holding the session's
/// transcript for the rig's folder, that folder as its start folder, its claude named by its own
/// process in `@cockpit_claude_pid` ([`Rig::mark`]), and the draft mark that says it holds no
/// unsent or queued text.
/// The pane is waited for until its process runs so.
fn claude_pane(r: &Rig, id: &str) -> String {
    let bin = r.dir.join("claude");
    if !bin.exists() {
        fake::copy_exec(Path::new("/bin/bash"), &bin);
    }
    // two commands: bash would exec a lone last one, and the pane would run sleep
    let hold = r.dir.join("hold.sh");
    std::fs::write(&hold, "sleep 300; :\n").unwrap();
    let (b, h, d) = (bin.display().to_string(), hold.display().to_string(), r.dir.display().to_string());
    let pane = r.tmux(&[
        "new-window",
        "-d",
        "-P",
        "-F",
        "#{pane_id}",
        "-t",
        "t:",
        "-c",
        &d,
        &format!("exec {b} {h}"),
    ]);
    fake::settle(&r.sock, &pane, "claude", &[&b, &h]);
    claude_opts(r, &pane, id);
    // #2673: the account mod's draft mark for that claude: no unsent or queued text
    r.mark(&pane, &r.pid(&pane), "0");
    pane
}

/// #2671: the options a claude's hooks write on `pane` for session `id`: its transcript for the
/// rig's folder in the config dir `.claude-2`, that folder as its start folder, and its turn done.
fn claude_opts(r: &Rig, pane: &str, id: &str) {
    let d = r.dir.display().to_string();
    let cfg = r.dir.join(".claude-2");
    let slug: String = d
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' })
        .collect();
    let projects = cfg.join("projects").join(slug);
    std::fs::create_dir_all(&projects).unwrap();
    std::fs::write(projects.join(format!("{id}.jsonl")), "{}\n").unwrap();
    for (o, v) in [
        ("@cockpit_session", id),
        ("@panestate", "done"),
        ("@cockpit_cfg", cfg.to_str().unwrap()),
        ("@cockpit_resume_dir", d.as_str()),
    ] {
        r.tmux(&["set-option", "-p", "-t", pane, o, v]);
    }
}

/// #2671: the name `@cockpit_claude_pid` gives process `pid`, `<pid>:<start>`, its start the
/// 22nd field of its `/proc` stat, counted after the comm's last `)`, as a claude's SessionStart
/// writes it.
fn proc_mark(pid: &str) -> String {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    let after = stat.rsplit_once(')').map_or("", |(_, rest)| rest);
    let start = after.split_whitespace().nth(19).unwrap_or_default();
    format!("{pid}:{start}")
}

/// #2671: a pane whose shell runs claude as its foreground job with `env` set for it alone, as an
/// alias or `env VAR=x claude` gives it: an interactive bash, whose job control puts claude in a
/// process group of its own, so tmux names the pane claude. Its claude's marks name the child.
fn shell_claude_pane(r: &Rig, id: &str, env: &str) -> String {
    let bin = r.dir.join("claude");
    if !bin.exists() {
        fake::copy_exec(Path::new("/bin/bash"), &bin);
    }
    let hold = r.dir.join("hold.sh");
    std::fs::write(&hold, "sleep 300; :\n").unwrap();
    let (b, h, d) = (bin.display().to_string(), hold.display().to_string(), r.dir.display().to_string());
    let run = format!("exec /bin/bash --norc --noprofile -i -c '{env} {b} {h}; sleep 300'");
    let pane = r.tmux(&["new-window", "-d", "-P", "-F", "#{pane_id}", "-t", "t:", "-c", &d, &run]);
    let shell = r.pid(&pane);
    let mut child = String::new();
    for _ in 0..100 {
        child = std::fs::read_to_string(format!("/proc/{shell}/task/{shell}/children")).unwrap_or_default();
        if r.tmux(&["display-message", "-p", "-t", &pane, "#{pane_current_command}"]) == "claude" && !child.trim().is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let child = child.split_whitespace().next().unwrap_or_default().to_string();
    claude_opts(r, &pane, id);
    r.mark(&pane, &child, "0");
    pane
}

/// #2671: the claude a restart resumes, COCKPIT_CLAUDE: it writes its arguments to `resumed`, then
/// by the file `mode`: `fail` says why and exits 1, as `claude --resume` of a conversation it
/// cannot find does, `quiet` runs on with no SessionStart, `gone` exits 0 at once, which closes
/// the pane, `kill` dies by SIGKILL, and else it writes the new claude's mark, as its SessionStart
/// would, and runs on.
fn resumed_claude(r: &Rig) -> PathBuf {
    let d = r.dir.display();
    let body = format!(
        concat!(
            "#!/bin/sh\n",
            "printf '%s\\n' \"$@\" > '{d}/resumed'\n",
            "case \"$(cat '{d}/mode' 2>/dev/null)\" in\n",
            "  fail) echo 'No conversation found with that session ID'; exit 1 ;;\n",
            "  quiet) exec sleep 300 ;;\n",
            "  gone) exit 0 ;;\n",
            "  kill) kill -KILL $$ ;;\n",
            "esac\n",
            // its own server by its socket, as TMUX names it: never a tmux found by name alone
            "tmux -S \"${{TMUX%%,*}}\" set-option -p -t \"$TMUX_PANE\" @cockpit_claude_pid 9:99\n",
            "exec sleep 300\n"
        ),
        d = d
    );
    let at = r.dir.join("resumed-claude");
    std::fs::write(&at, body).unwrap();
    std::fs::set_permissions(&at, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    at
}

impl Rig {
    /// #2671: `cockpit-tui resume restart` with `args` on the rig's server, its folder as HOME and
    /// the state folder, an empty managed settings folder and [`resumed_claude`] as the claude.
    fn restart(&self, args: &[&str]) -> (Option<i32>, String, String) {
        self.restart_by(&self.own(), args)
    }

    /// [`Rig::restart`] with `tmux` as COCKPIT_TMUX, as a [`Rig::shim`].
    fn restart_by(&self, tmux: &str, args: &[&str]) -> (Option<i32>, String, String) {
        self.restart_env(tmux, &[], args)
    }

    /// [`Rig::restart_by`] with the variables `env` set too.
    fn restart_env(&self, tmux: &str, env: &[(&str, &Path)], args: &[&str]) -> (Option<i32>, String, String) {
        let state = self.dir.join("state");
        let managed = self.dir.join("managed");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::create_dir_all(&managed).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
            .arg("resume")
            .arg("restart")
            .args(args)
            .env("COCKPIT_TMUX", tmux)
            .env("COCKPIT_LOG", self.dir.join("tui.log"))
            .env("HOME", &self.dir)
            .env("XDG_STATE_HOME", &state)
            .env("COCKPIT_MANAGED_DIR", &managed)
            .env("COCKPIT_CLAUDE", resumed_claude(self))
            .envs(env.iter().copied())
            .env_remove("TMUX")
            .output()
            .unwrap();
        (out.status.code(), text(&out.stdout), text(&out.stderr))
    }

    /// #2671: the board's R pressed on `pane` ([`cockpit_tui::board::restart_ask`]), in this
    /// process ([`Rig::in_env`]).
    fn press(&self, pane: &cockpit_tui::data::Pane) -> Result<Option<cockpit_tui::board::ConfirmAsk>, String> {
        self.in_env(|| cockpit_tui::board::restart_ask(pane))
    }

    /// #2671: the board's R pressed on the list header of session `t`, the rig's, over `panes`
    /// in list order, the board opened from `opener` ([`cockpit_tui::board::header_restart_ask`]):
    /// its question and the exit its `y` writes.
    fn press_head(&self, panes: Vec<cockpit_tui::data::Pane>, opener: &str) -> Result<(String, cockpit_tui::board::Exit), String> {
        let head = cockpit_tui::board::extra('R').unwrap().head.expect("R acts on a header");
        let ask = self.in_env(|| head("t", panes, opener))?.expect("a header always asks");
        let targets = ask.targets.expect("a header's read names its panes");
        Ok((ask.text, cockpit_tui::board::exit_for("restart", &targets)))
    }

    /// #2671: `f` in this process with the variables [`Rig::restart_env`] gives the command, each
    /// put back after.
    fn in_env<T>(&self, f: impl FnOnce() -> T) -> T {
        let state = self.dir.join("state");
        let managed = self.dir.join("managed");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::create_dir_all(&managed).unwrap();
        let set: [(&str, std::ffi::OsString); 5] = [
            ("COCKPIT_TMUX", self.own().into()),
            ("COCKPIT_LOG", self.dir.join("tui.log").into()),
            ("HOME", self.dir.clone().into()),
            ("XDG_STATE_HOME", state.into()),
            ("COCKPIT_MANAGED_DIR", managed.into()),
        ];
        let held = fake::env_lock();
        let was: Vec<(&str, Option<std::ffi::OsString>)> = [
            "COCKPIT_TMUX",
            "COCKPIT_LOG",
            "HOME",
            "XDG_STATE_HOME",
            "COCKPIT_MANAGED_DIR",
            "TMUX",
            "TMUX_PANE",
        ]
        .into_iter()
        .map(|k| (k, std::env::var_os(k)))
        .collect();
        for (k, v) in &set {
            unsafe { fake::set_var(&held, k, v) };
        }
        for k in ["TMUX", "TMUX_PANE"] {
            unsafe { fake::remove_var(&held, k) };
        }
        let got = f();
        for (k, v) in was {
            match v {
                Some(v) => unsafe { fake::set_var(&held, k, v) },
                None => unsafe { fake::remove_var(&held, k) },
            }
        }
        drop(held);
        got
    }

    /// The pane's process, which a respawn replaces.
    fn pid(&self, pane: &str) -> String {
        self.tmux(&["display-message", "-p", "-t", pane, "#{pane_pid}"])
    }

    /// #2671: names process `claude` as `pane`'s claude in `@cockpit_claude_pid`, as its
    /// SessionStart does, and sets the account mod's draft mark `<draft> <that name>`: `0` no
    /// unsent or queued text, `1` some.
    fn mark(&self, pane: &str, claude: &str, draft: &str) {
        let m = proc_mark(claude);
        self.tmux(&["set-option", "-p", "-t", pane, "@cockpit_claude_pid", &m]);
        self.tmux(&["set-option", "-p", "-t", pane, "@cockpit_draft", &format!("{draft} {m}")]);
    }

    /// #2671: a tmux for COCKPIT_TMUX that runs the shell `case` arms `arms` on its arguments
    /// first, then the rig's server with them.
    fn shim(&self, arms: &str) -> String {
        let at = self.dir.join("tmux-shim");
        let body = format!("#!/bin/sh\ncase \"$*\" in\n{arms}\nesac\nexec tmux -L {} \"$@\"\n", self.sock);
        std::fs::write(&at, body).unwrap();
        std::fs::set_permissions(&at, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        at.display().to_string()
    }
}

/// #2671: `resume restart` resumes the pane's session in the same pane, with `--resume` and the id,
/// and once the new claude's mark is there it unsets the `remain-on-exit` it set for the start, so a
/// later exit of that claude closes the pane as before.
#[test]
fn restart_resumes_the_session_in_its_own_pane_and_unsets_remain_on_exit() {
    let Some(r) = Rig::start("restart") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let pane = claude_pane(&r, ID);
    let was = r.pid(&pane);
    let (code, out, err) = r.restart(&[&pane]);
    assert_eq!(
        (code, out.as_str()),
        (
            Some(0),
            format!("cockpit: {pane} restarted and resumed session 0b5e7c1a\n").as_str()
        ),
        "{err}"
    );
    let resumed = std::fs::read_to_string(r.dir.join("resumed")).unwrap_or_default();
    assert_eq!(resumed, format!("--resume\n{ID}\n"));
    assert_ne!(r.pid(&pane), was, "the same pane runs a new process");
    assert_eq!(
        r.tmux(&["show-options", "-pv", "-t", &pane, "remain-on-exit"]),
        "",
        "unset once the claude is there"
    );
    assert_eq!(r.tmux(&["show-options", "-pv", "-t", &pane, "@cockpit_session"]), ID);
}

/// #2671, #2673: each yes restarts the pane it covers. A yes to unsent or queued text goes past a
/// draft mark that says the pane holds such text, with no draft gate around the restart: the person
/// said yes to losing it. A yes to the background goes past a claude with no state from its hooks,
/// as before its first prompt or after Esc, behind the draft gate, which its mark of no unsent or
/// queued text lets through. Each row on a pane of its own, the one before closed first.
#[test]
fn restart_with_a_yes_goes_past_what_it_covers() {
    let Some(r) = Rig::start("restartyes") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let typed = |r: &Rig, p: &str| r.mark(p, &r.pid(p), "1");
    let no_state = |r: &Rig, p: &str| {
        r.tmux(&["set-option", "-pu", "-t", p, "@panestate"]);
    };
    // how each row sets its pane up before the restart
    type Setup<'a> = &'a dyn Fn(&Rig, &str);
    let rows: [(&str, Setup); 2] = [("--yes=text", &typed), ("--yes=background", &no_state)];
    for (yes, set) in rows {
        let pane = claude_pane(&r, ID);
        set(&r, &pane);
        let (code, out, err) = r.restart(&[&pane, yes]);
        assert_eq!(
            (code, out.as_str()),
            (
                Some(0),
                format!("cockpit: {pane} restarted and resumed session 0b5e7c1a\n").as_str()
            ),
            "{yes}: {err}"
        );
        r.tmux(&["kill-pane", "-t", &pane]);
    }
}

/// #2671: a flag a save leaves out is not passed to the resumed claude. Before any write the
/// restart refuses to drop it without a yes to what it drops, `--yes=dropped`, as `--yes=text` and
/// `--yes=background` cover other things, and with that yes its line names it, as the layout
/// restore does.
#[test]
fn a_restart_names_the_flags_it_leaves_out() {
    let Some(r) = Rig::start("restartleft") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let pane = claude_pane(&r, ID);
    let (b, h) = (r.dir.join("claude"), r.dir.join("hold.sh"));
    let (b, h) = (b.display().to_string(), h.display().to_string());
    // the same claude with one more flag, its pane options kept by the respawn
    r.tmux(&["respawn-pane", "-k", "-t", &pane, &format!("exec {b} {h} --verbose")]);
    fake::settle(&r.sock, &pane, "claude", &[&b, &h, "--verbose"]);
    r.mark(&pane, &r.pid(&pane), "0");
    let was = r.pid(&pane);
    // each refusal names the words the yes gave and the one it needs, never a plain --yes
    for (yes, flags) in [
        (&[][..], "--yes=dropped"),
        (&["--yes=text"], "--yes=dropped --yes=text"),
        (&["--yes=background"], "--yes=dropped --yes=background"),
    ] {
        let mut args = vec![pane.as_str()];
        args.extend_from_slice(yes);
        let why = format!(
            "cockpit-tui: resume: {pane} was not restarted: a resume starts it without --verbose: pass {flags} to restart it anyway\n"
        );
        assert_eq!(r.restart(&args), (Some(1), String::new(), why), "{yes:?}");
    }
    assert_eq!(r.pid(&pane), was, "nothing restarted");
    let (code, out, err) = r.restart(&[&pane, "--yes=dropped"]);
    assert_eq!(
        (code, out.as_str()),
        (
            Some(0),
            format!("cockpit: {pane} restarted and resumed session 0b5e7c1a, without --verbose\n").as_str()
        ),
        "{err}"
    );
    let resumed = std::fs::read_to_string(r.dir.join("resumed")).unwrap_or_default();
    assert_eq!(resumed, format!("--resume\n{ID}\n"));
}

/// #2671: a resume that claude ends in an error keeps the pane, dead, with claude's words on it, and
/// the restart says so with claude's exit status. It never starts a new conversation in its place.
#[test]
fn a_failed_resume_keeps_the_pane_with_claudes_words() {
    let Some(r) = Rig::start("restartfail") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let pane = claude_pane(&r, ID);
    std::fs::write(r.dir.join("mode"), "fail").unwrap();
    let (code, out, err) = r.restart(&[&pane]);
    let why = format!(
        "cockpit-tui: resume: {pane} did not resume 0b5e7c1a: claude exited with status 1. The pane stays open with claude's words: read them, then close it with x on the board\n"
    );
    assert_eq!((code, out, err), (Some(3), String::new(), why));
    assert_eq!(r.tmux(&["display-message", "-p", "-t", &pane, "#{pane_dead}"]), "1");
    let screen = r.tmux(&["capture-pane", "-p", "-t", &pane]);
    assert!(screen.contains("No conversation found with that session ID"), "{screen}");
    assert!(screen.contains("Pane is dead (status 1"), "{screen}");
}

/// #2671: a new claude that never shows in 30 s leaves whether it resumed unknown: exit 4, and the
/// line says what the person sees on the pane and what to do.
#[test]
fn a_restart_whose_new_claude_never_shows_says_what_to_look_at() {
    let Some(r) = Rig::start("restartquiet") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let pane = claude_pane(&r, ID);
    std::fs::write(r.dir.join("mode"), "quiet").unwrap();
    let (code, out, err) = r.restart(&[&pane]);
    let why = format!(
        "cockpit-tui: resume: {pane} showed no new claude in 30 s, so whether it resumed 0b5e7c1a is not known. Look at the pane: claude's own screen means it resumed. An error there means it did not, and the pane stays open with it until you close it with x on the board\n"
    );
    assert_eq!((code, out, err), (Some(4), String::new(), why));
    // the old claude's account mod marks went in the restart's own call: a new claude whose mod
    // never writes its own leaves no mark that names the old one
    assert_eq!(r.tmux(&["show-options", "-pv", "-t", &pane, "@cockpit_draft"]), "");
    assert_ne!(
        r.tmux(&["show-options", "-pv", "-t", &pane, "@cockpit_session"]),
        "",
        "the session stays"
    );
}

/// #2671: a claude that is not the one its hooks last named in `@cockpit_claude_pid`, as one
/// started with its hooks off, may hold another conversation than the pane's session: the restart
/// refuses it before any write, so it never ends that claude to resume another conversation.
#[test]
fn restart_refuses_a_claude_its_hooks_did_not_name() {
    let Some(r) = Rig::start("restartother") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let p = claude_pane(&r, ID);
    let was = r.pid(&p);
    r.tmux(&["set-option", "-p", "-t", &p, "@cockpit_claude_pid", "1:1"]);
    r.tmux(&["set-option", "-p", "-t", &p, "@cockpit_draft", "0 1:1"]);
    let why = format!(
        "cockpit-tui: resume: {p} was not restarted: its claude is not the claude its hooks last named, as with a claude started with its hooks off, so session 0b5e7c1a may not be its conversation\n"
    );
    assert_eq!(r.restart(&[&p]), (Some(1), String::new(), why));
    assert_eq!(r.pid(&p), was, "nothing restarted");
}

/// #2671: a claude whose process cannot be read, here under a COCKPIT_PROC_DIR with nothing in it,
/// cannot be checked against the claude its hooks named, so the restart refuses it before any
/// write.
#[test]
fn restart_refuses_a_claude_whose_process_cannot_be_read() {
    let Some(r) = Rig::start("restartproc") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let p = claude_pane(&r, ID);
    let was = r.pid(&p);
    let empty = r.dir.join("proc");
    std::fs::create_dir_all(&empty).unwrap();
    let why = format!(
        "cockpit-tui: resume: {p} was not restarted: its claude process cannot be read, so cockpit cannot tell whether it holds session 0b5e7c1a\n"
    );
    assert_eq!(
        r.restart_env(&r.own(), &[("COCKPIT_PROC_DIR", empty.as_path())], &[&p]),
        (Some(1), String::new(), why)
    );
    assert_eq!(r.pid(&p), was, "nothing restarted");
}

/// #2671: the last look reads the pane's account again, as the switch's does: a pane on another
/// account since the restart's first read, here the account folder `.claude-3` set as its
/// `@cockpit_cfg` as the restart lists the panes, is left as it is.
#[test]
fn a_restart_reads_the_account_again_before_it_writes() {
    let Some(r) = Rig::start("restartacct") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let p = claude_pane(&r, ID);
    let was = r.pid(&p);
    let three = r.dir.join(".claude-3");
    std::fs::create_dir_all(three.join("projects")).unwrap();
    let once = r.dir.join("listed");
    let shim = r.shim(&format!(
        "  *list-panes*'#{{pane_current_command}}'*) [ -e '{o}' ] || {{ : > '{o}'; tmux -L {s} set-option -p -t {p} @cockpit_cfg '{t}'; }} ;;",
        o = once.display(),
        s = r.sock,
        t = three.display()
    ));
    let why = format!("cockpit-tui: resume: {p} is on 3, not 2 as when the restart read it: nothing changed\n");
    assert_eq!(r.restart_by(&shim, &[&p]), (Some(1), String::new(), why));
    assert_eq!(r.pid(&p), was, "nothing restarted");
}

/// #2671: a login, provider or base URL variable the claude got that its pane's shell was not
/// started with, as an API key, changes its session: the restart refuses to drop it before any
/// write without a yes to what it drops, `--yes=dropped`, as `--yes=text` and `--yes=background` cover
/// other things, and names it by its name, never its value.
#[test]
fn a_restart_refuses_to_drop_an_api_key_without_a_yes_to_it() {
    let Some(r) = Rig::start("restartdrop") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let value = "sk-ant-test-0123456789";
    let key = shell_claude_pane(&r, ID, &format!("ANTHROPIC_API_KEY={value}"));
    let was = r.pid(&key);
    for (yes, flags) in [
        (&[][..], "--yes=dropped"),
        (&["--yes=text"], "--yes=dropped --yes=text"),
        (&["--yes=background"], "--yes=dropped --yes=background"),
        (&["--yes=text", "--yes=background"], "--yes=dropped --yes=text --yes=background"),
    ] {
        let mut args = vec![key.as_str()];
        args.extend_from_slice(yes);
        let why = format!(
            "cockpit-tui: resume: {key} was not restarted: a resume starts it without the env ANTHROPIC_API_KEY: pass {flags} to restart it anyway\n"
        );
        let (code, out, err) = r.restart(&args);
        assert_eq!((code, out.as_str(), err.as_str()), (Some(1), "", why.as_str()), "{yes:?}");
        assert!(!err.contains(value), "no value in the refusal: {err}");
    }
    assert_eq!(r.pid(&key), was, "nothing restarted");
}

/// #2671: one refusal names all a restart with no yes may lose, unsent or queued text, a background
/// command of a claude with no state from its hooks, and an API key its resume drops, and the word
/// for each, never a plain --yes, which would say yes to more than it named.
#[test]
fn a_restart_names_all_it_may_lose_at_once() {
    let Some(r) = Rig::start("restartall") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let key = shell_claude_pane(&r, ID, "ANTHROPIC_API_KEY=sk-ant-test-0123456789");
    let m = r.tmux(&["display-message", "-p", "-t", &key, "#{@cockpit_claude_pid}"]);
    r.tmux(&["set-option", "-p", "-t", &key, "@cockpit_draft", &format!("1 {m}")]);
    r.tmux(&["set-option", "-pu", "-t", &key, "@panestate"]);
    let was = r.pid(&key);
    let why = format!(
        "cockpit-tui: resume: {key} was not restarted: it holds unsent or queued text, and a restart loses any such text, and it has no state from its hooks, as before its first prompt or after Esc, so a background command may still be running, and claude would lose track of it, and a resume starts it without the env ANTHROPIC_API_KEY: pass --yes=dropped --yes=text --yes=background to restart it anyway\n"
    );
    assert_eq!(r.restart(&[&key]), (Some(1), String::new(), why));
    assert_eq!(r.pid(&key), was, "nothing restarted");
}

/// #2671: what no yes can solve is refused before the yes line: a pane that holds unsent or queued
/// text and that the account mod bills is refused for its bill, so a person who says yes to the
/// text is not refused for the bill after all.
#[test]
fn a_restart_refuses_what_no_yes_solves_first() {
    let Some(r) = Rig::start("restartorder") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let p = claude_pane(&r, ID);
    r.mark(&p, &r.pid(&p), "1");
    r.tmux(&["set-option", "-p", "-t", &p, "@cockpit_bill", "3"]);
    let was = r.pid(&p);
    let why = format!(
        "cockpit-tui: resume: {p} was not restarted: the account mod bills it to 3, and a restart would end that bill, so it would run on its login account\n"
    );
    assert_eq!(r.restart(&[&p]), (Some(1), String::new(), why));
    assert_eq!(r.pid(&p), was, "nothing restarted");
}

/// #2671: a variable that changes nothing of the session, PATH here, as a shell's startup files
/// export many, asks no yes: the restart goes, and its line names it.
#[test]
fn a_restart_goes_without_a_path_and_names_it() {
    let Some(r) = Rig::start("restartpath") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let p = shell_claude_pane(&r, ID, "PATH=/usr/bin:/bin:/zz2671");
    let (code, out, err) = r.restart(&[&p]);
    let head = format!("cockpit: {p} restarted and resumed session 0b5e7c1a, without the env ");
    assert_eq!(code, Some(0), "{err}");
    assert!(out.starts_with(&head) && out.contains("PATH"), "{out}");
}

/// #2671: a yes to what the resume drops is no yes to unsent or queued text: a pane that holds such
/// text and a flag the resume leaves out is refused with `--yes=dropped` alone, and left as it is.
/// The refusal names both words, as `--yes=text` alone would drop the yes it was given.
#[test]
fn a_yes_to_what_a_resume_drops_is_no_yes_to_typed_text() {
    let Some(r) = Rig::start("restartdroptext") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let pane = claude_pane(&r, ID);
    let (b, h) = (r.dir.join("claude"), r.dir.join("hold.sh"));
    let (b, h) = (b.display().to_string(), h.display().to_string());
    r.tmux(&["respawn-pane", "-k", "-t", &pane, &format!("exec {b} {h} --verbose")]);
    fake::settle(&r.sock, &pane, "claude", &[&b, &h, "--verbose"]);
    r.mark(&pane, &r.pid(&pane), "1");
    let was = r.pid(&pane);
    let why = format!(
        "cockpit-tui: resume: {pane} was not restarted: it holds unsent or queued text, and a restart loses any such text: pass --yes=dropped --yes=text to restart it anyway\n"
    );
    assert_eq!(r.restart(&[&pane, "--yes=dropped"]), (Some(1), String::new(), why));
    assert_eq!(r.pid(&pane), was, "nothing restarted");
}

/// #2671: the draft gate that leaves a pane through R says what to do in R's words: a turn that
/// started when tmux was to restart it is restarted once it is done. Here the turn starts as the
/// gate's call reaches tmux.
#[test]
fn a_restart_the_gate_leaves_says_restart_it_once_it_is_done() {
    let Some(r) = Rig::start("restartgate") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let p = claude_pane(&r, ID);
    let was = r.pid(&p);
    let shim = r.shim(&format!(
        "  *respawn-pane*) tmux -L {} set-option -p -t {p} @panestate running ;;",
        r.sock
    ));
    let why =
        format!("cockpit-tui: resume: {p} was not restarted: its turn started when tmux was to restart it: restart it once it is done\n");
    assert_eq!(r.restart_by(&shim, &[&p]), (Some(1), String::new(), why));
    assert_eq!(r.pid(&p), was, "nothing restarted");
}

/// #2671: right before its write the restart reads the pane again: a turn that started after its
/// first read, here as it lists the panes for its session elsewhere, leaves the pane as it is.
#[test]
fn a_restart_reads_the_pane_again_before_it_writes() {
    let Some(r) = Rig::start("restartagain") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let p = claude_pane(&r, ID);
    let was = r.pid(&p);
    let once = r.dir.join("listed");
    let shim = r.shim(&format!(
        "  *list-panes*'#{{pane_current_command}}'*) [ -e '{o}' ] || {{ : > '{o}'; tmux -L {s} set-option -p -t {p} @panestate running; }} ;;",
        o = once.display(),
        s = r.sock
    ));
    let why =
        format!("cockpit-tui: resume: {p} started working (running) after the restart read it, so it was not restarted: nothing changed\n");
    assert_eq!(r.restart_by(&shim, &[&p]), (Some(1), String::new(), why));
    assert_eq!(r.pid(&p), was, "nothing restarted");
}

/// #2671: a new claude that exits 0 at once closes the pane, as `remain-on-exit failed` keeps only
/// a failed one: the wait ends when the pane is gone, and says the session did not resume there.
#[test]
fn a_restart_whose_pane_closes_says_it_did_not_resume() {
    let Some(r) = Rig::start("restartgone") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let pane = claude_pane(&r, ID);
    std::fs::write(r.dir.join("mode"), "gone").unwrap();
    let why = format!(
        "cockpit-tui: resume: {pane} closed before its new claude showed, so session 0b5e7c1a did not resume in it: a claude that exits with status 0 closes its pane\n"
    );
    assert_eq!(r.restart(&[&pane]), (Some(3), String::new(), why));
    assert_eq!(
        r.tmux(&["list-panes", "-a", "-F", "#{pane_id}"])
            .lines()
            .filter(|l| *l == pane)
            .count(),
        0
    );
}

/// #2671: a resumed claude a signal killed keeps its pane, dead, and the line names the signal.
#[test]
fn a_resume_a_signal_ends_names_the_signal() {
    let Some(r) = Rig::start("restartkill") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let pane = claude_pane(&r, ID);
    std::fs::write(r.dir.join("mode"), "kill").unwrap();
    let why = format!(
        "cockpit-tui: resume: {pane} did not resume 0b5e7c1a: claude was killed by signal 9. The pane stays open with claude's words: read them, then close it with x on the board\n"
    );
    assert_eq!(r.restart(&[&pane]), (Some(3), String::new(), why));
    assert_eq!(r.tmux(&["display-message", "-p", "-t", &pane, "#{pane_dead}"]), "1");
}

/// #2671: a new claude that showed, whose `remain-on-exit` tmux would not unset, resumed: exit 4,
/// and the line says a later exit of its claude leaves the pane open, with tmux's words.
#[test]
fn a_restart_that_cannot_unset_remain_on_exit_says_so() {
    let Some(r) = Rig::start("restartkeep") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let p = claude_pane(&r, ID);
    // the shim sees the -u that every COCKPIT_TMUX call starts with (data::split_tmux_argv)
    let shim = r.shim(&format!(
        "  \"-u set-option -pu -t {p} remain-on-exit\") echo 'refused by the test' >&2; exit 1 ;;"
    ));
    let (code, out, err) = r.restart_by(&shim, &[&p]);
    let head = format!(
        "cockpit-tui: resume: {p} resumed 0b5e7c1a, but tmux did not unset its remain-on-exit, so a later exit of its claude leaves the pane open: "
    );
    assert_eq!((code, out.as_str()), (Some(4), ""), "{err}");
    assert!(err.starts_with(&head) && err.contains("refused by the test"), "{err}");
}

/// #2671, #2695: an unset of `remain-on-exit` tmux does not answer in 2 s may still land, so the
/// line says whether it did is not known and that the pane may stay open, still exit 4.
#[test]
fn a_restart_whose_unset_of_remain_on_exit_tmux_answers_late_says_it_is_not_known() {
    let Some(r) = Rig::start("restartlate") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let p = claude_pane(&r, ID);
    let shim = r.shim(&format!("  \"-u set-option -pu -t {p} remain-on-exit\") sleep 3 ;;"));
    let said = format!(
        "cockpit-tui: resume: {p} resumed 0b5e7c1a, but whether tmux unset its remain-on-exit is not known, so a later exit of its claude may leave the pane open: tmux did not answer set-option in 2 s; it may still do it\n"
    );
    assert_eq!(r.restart_by(&shim, &[&p]), (Some(4), String::new(), said));
}

/// #2671: the board's R passes the claude its row showed, `--seen <pid>/<session>`: the same claude
/// restarts, and a pane that runs another claude by the last read before the write, as one
/// restarted since the key press, is left as it is, in words that say so.
#[test]
fn a_restart_leaves_a_pane_that_runs_another_claude_than_when_the_key_was_pressed() {
    let Some(r) = Rig::start("restartseen") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let p = claude_pane(&r, ID);
    let was = r.pid(&p);
    let other = format!("{}/{ID}", u32::MAX);
    let why = format!("cockpit-tui: resume: {p} runs another claude than when it was read: nothing changed\n");
    assert_eq!(r.restart(&[&p, "--seen", &other]), (Some(1), String::new(), why));
    assert_eq!(r.pid(&p), was, "nothing restarted");
    let seen = format!("{was}/{ID}");
    let (code, out, err) = r.restart(&[&p, "--seen", &seen]);
    assert_eq!(
        (code, out.as_str()),
        (Some(0), format!("cockpit: {p} restarted and resumed session 0b5e7c1a\n").as_str()),
        "{err}"
    );
}

/// #2671, #2673: R passes no --yes=text for a draft mark of 0, so the draft gate guards the
/// restart: text typed after the question, here as tmux is to restart the pane, leaves the pane as
/// it is, and the refusal says so and what to pass.
#[test]
fn text_typed_after_the_question_leaves_the_pane_through_the_draft_gate() {
    let Some(r) = Rig::start("restarttyped") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let p = claude_pane(&r, ID);
    let was = r.pid(&p);
    let m = r.tmux(&["display-message", "-p", "-t", &p, "#{@cockpit_claude_pid}"]);
    let shim = r.shim(&format!(
        "  *if-shell*) tmux -L {} set-option -p -t {p} @cockpit_draft '1 {m}' ;;",
        r.sock
    ));
    let why = format!("cockpit-tui: resume: {p} was not restarted: it holds unsent or queued text: pass --yes=text to restart it anyway\n");
    assert_eq!(r.restart_by(&shim, &[&p]), (Some(1), String::new(), why));
    assert_eq!(r.pid(&p), was, "nothing restarted");
}

/// #2671: under COCKPIT_READONLY the restart writes nothing, as the switch writes nothing: tmux's
/// write is refused, and the line says tmux did not restart the pane.
#[test]
fn a_restart_under_cockpit_readonly_writes_nothing() {
    let Some(r) = Rig::start("restartro") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let p = claude_pane(&r, ID);
    let was = r.pid(&p);
    let why = format!("cockpit-tui: resume: tmux did not restart {p}\n");
    assert_eq!(
        r.restart_env(&r.own(), &[("COCKPIT_READONLY", Path::new("1"))], &[&p]),
        (Some(1), String::new(), why)
    );
    assert_eq!(r.pid(&p), was, "nothing restarted");
}

/// #2671: the board's R refuses at the key press what no yes lets `resume restart` restart, by the
/// restart's own read and words: a pane the account mod bills, and a flag a save cannot pass again.
/// The refusal is the board's note, and no question opens.
#[test]
fn the_board_refuses_r_at_the_press_where_no_yes_helps() {
    let Some(r) = Rig::start("restartpress") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let p = claude_pane(&r, ID);
    let pane = cockpit_tui::data::Pane {
        id: p.clone(),
        wher: "t:1".into(),
        ..Default::default()
    };
    r.tmux(&["set-option", "-p", "-t", &p, "@cockpit_bill", "3"]);
    let bill =
        "✕ not restarted: t:1: the account mod bills it to 3, and a restart would end that bill, so it would run on its login account";
    assert_eq!(r.press(&pane), Err(bill.to_string()));
    r.tmux(&["set-option", "-pu", "-t", &p, "@cockpit_bill"]);
    let (b, h, d) = (r.dir.join("claude"), r.dir.join("hold.sh"), r.dir.display().to_string());
    let (b, h) = (b.display().to_string(), h.display().to_string());
    let gone = format!("{d}/gone.json");
    r.tmux(&["respawn-pane", "-k", "-t", &p, &format!("exec {b} {h} --settings {gone}")]);
    fake::settle(&r.sock, &p, "claude", &[&b, &h, "--settings", &gone]);
    r.mark(&p, &r.pid(&p), "0");
    assert_eq!(
        r.press(&pane),
        Err(format!("✕ not restarted: t:1: --settings {gone}: no file there"))
    );
}

/// #2671: the board's row of claude `pane` of the rig, its session `id` and its turn `state`, at
/// `wher`, as the board reads it for R.
fn row(r: &Rig, pane: &str, id: &str, wher: &str, state: &str) -> cockpit_tui::data::Pane {
    cockpit_tui::data::Pane {
        id: pane.into(),
        wher: wher.into(),
        cmd: "claude".into(),
        state: state.into(),
        sess: id.into(),
        pid: r.pid(pane),
        ..Default::default()
    }
}

const ID2: &str = "1c6f8b2d-4a3e-4f9c-8b7d-2e3f4a5b6c7d";

/// #2671: R on a session's header restarts each idle claude in it, from the one confirm: the
/// action line names both panes, the pane the board was opened from last, and each pane's own
/// claude restarts it, each in its own pane.
#[test]
fn r_on_a_header_restarts_each_idle_claude_in_it() {
    let Some(r) = Rig::start("restarthead") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let (a, b) = (claude_pane(&r, ID), claude_pane(&r, ID2));
    let ps = vec![row(&r, &a, ID, "t:1", "done"), row(&r, &b, ID2, "t:2", "done")];
    let (ask, x) = r.press_head(ps, &a).unwrap();
    assert_eq!(ask, "Restart 2 idle claudes in t? Each resumes its session.");
    assert_eq!(x.line, format!("restart {b} {a}"), "the opener last");
    let seen: Vec<String> = x.expect.unwrap().split(' ').map(String::from).collect();
    assert_eq!(seen, [format!("{}/{ID2}", r.pid(&b)), format!("{}/{ID}", r.pid(&a))]);
    assert_eq!(x.yes, None, "both marks say no unsent text");
    for (p, s) in [(&b, &seen[0]), (&a, &seen[1])] {
        let was = r.pid(p);
        let (code, out, err) = r.restart(&[p.as_str(), "--seen", s.as_str()]);
        assert_eq!(code, Some(0), "{p}: {out}{err}");
        assert_ne!(r.pid(p), was, "{p} runs a new process");
    }
}

/// #2671: R on a header skips a busy claude and counts it, and restarts the idle one alone.
#[test]
fn r_on_a_header_skips_a_busy_claude_and_counts_it() {
    let Some(r) = Rig::start("restartheadbusy") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let (a, b) = (claude_pane(&r, ID), claude_pane(&r, ID2));
    r.tmux(&["set-option", "-p", "-t", &b, "@panestate", "running"]);
    let ps = vec![row(&r, &a, ID, "t:1", "done"), row(&r, &b, ID2, "t:2", "running")];
    let (ask, x) = r.press_head(ps, "%999").unwrap();
    assert_eq!(ask, "Restart 1 idle claude in t? It resumes its session. Skipped: 1 busy.");
    assert_eq!(x.line, format!("restart {a}"));
    let (was_a, was_b) = (r.pid(&a), r.pid(&b));
    let (code, out, err) = r.restart(&[a.as_str(), "--seen", x.expect.as_deref().unwrap()]);
    assert_eq!(code, Some(0), "{out}{err}");
    assert_ne!(r.pid(&a), was_a, "the idle claude restarted");
    assert_eq!(r.pid(&b), was_b, "the busy one runs as it ran");
}

/// #2671: each refusal comes before any write: the pane runs the process it ran, and stderr says
/// why. A transcript that is gone, a claude that ended while the question was open, a busy claude, a
/// doubted one without --yes, a bill of the account mod, the session in another pane too, a start
/// folder that is gone. Then a job's
/// viewer, a pane with no session id, an account that is gone, no start folder recorded, and an
/// agent on the list that is not claude.
#[test]
fn restart_refuses_before_any_write_and_says_why() {
    let Some(r) = Rig::start("restartno") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let refused = |pane: &str, args: &[&str], why: String| {
        let was = r.pid(pane);
        let mut all = vec![pane];
        all.extend_from_slice(args);
        assert_eq!(
            r.restart(&all),
            (Some(1), String::new(), format!("cockpit-tui: resume: {why}\n")),
            "{args:?}"
        );
        assert_eq!(r.pid(pane), was, "{why}: nothing restarted");
    };
    let p = claude_pane(&r, ID);
    let d = r.dir.display().to_string();
    let slug: String = d
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' })
        .collect();
    let transcript = r.dir.join(".claude-2/projects").join(&slug).join(format!("{ID}.jsonl"));
    std::fs::remove_file(&transcript).unwrap();
    refused(&p, &[], format!("{p} was not restarted: no transcript of 0b5e7c1a for {d}"));
    std::fs::write(&transcript, "{}\n").unwrap();

    r.tmux(&["set-option", "-p", "-t", &p, "@panestate", "running"]);
    refused(&p, &[], format!("{p} is running a turn: restart it once it is done"));
    r.tmux(&["set-option", "-pu", "-t", &p, "@panestate"]);
    refused(
        &p,
        &[],
        format!(
            "{p} was not restarted: it has no state from its hooks, as before its first prompt or after Esc, so a background command may still be running, and claude would lose track of it: pass --yes=background to restart it anyway"
        ),
    );
    r.tmux(&["set-option", "-p", "-t", &p, "@panestate", "done"]);

    // #2673: unsent or queued text, as the account mod's draft mark says, needs a yes to it
    r.mark(&p, &r.pid(&p), "1");
    refused(
        &p,
        &[],
        format!(
            "{p} was not restarted: it holds unsent or queued text, and a restart loses any such text: pass --yes=text to restart it anyway"
        ),
    );
    r.mark(&p, &r.pid(&p), "0");

    r.tmux(&["set-option", "-p", "-t", &p, "@cockpit_bill", "3"]);
    refused(
        &p,
        &[],
        format!(
            "{p} was not restarted: the account mod bills it to 3, and a restart would end that bill, so it would run on its login account"
        ),
    );
    r.tmux(&["set-option", "-pu", "-t", &p, "@cockpit_bill"]);

    let twin = claude_pane(&r, ID);
    refused(&p, &[], format!("{p} was not restarted: its session 0b5e7c1a runs in {twin} too"));
    r.tmux(&["kill-pane", "-t", &twin]);

    r.tmux(&["set-option", "-p", "-t", &p, "@cockpit_resume_dir", &format!("{d}/gone")]);
    refused(&p, &[], format!("{p} was not restarted: folder gone: {d}/gone"));
    r.tmux(&["set-option", "-p", "-t", &p, "@cockpit_resume_dir", &d]);

    r.tmux(&["set-option", "-p", "-t", &p, "@cockpit_job_name", "build"]);
    refused(
        &p,
        &[],
        format!("{p} shows a background job's session, not a claude of its own, so there is nothing to restart"),
    );
    r.tmux(&["set-option", "-pu", "-t", &p, "@cockpit_job_name"]);

    r.tmux(&["set-option", "-pu", "-t", &p, "@cockpit_session"]);
    refused(&p, &[], format!("{p} holds no session id, so there is nothing to resume"));
    r.tmux(&["set-option", "-p", "-t", &p, "@cockpit_session", ID]);

    let cfg = r.tmux(&["show-options", "-pv", "-t", &p, "@cockpit_cfg"]);
    r.tmux(&["set-option", "-p", "-t", &p, "@cockpit_cfg", &format!("{d}/.claude-9")]);
    refused(&p, &[], format!("{p} was not restarted: account gone: {d}/.claude-9"));
    r.tmux(&["set-option", "-p", "-t", &p, "@cockpit_cfg", &cfg]);

    r.tmux(&["set-option", "-pu", "-t", &p, "@cockpit_resume_dir"]);
    refused(
        &p,
        &[],
        format!("{p} was not restarted: its hooks recorded no start folder for its session"),
    );
    r.tmux(&["set-option", "-p", "-t", &p, "@cockpit_resume_dir", &d]);

    // another agent on the list in the pane, its options kept: an agent's row, but no claude's
    r.tmux(&["set-option", "-g", "@cockpit_agents_glob", "|claude|codex|"]);
    let codex = r.dir.join("codex");
    fake::copy_exec(Path::new("/bin/bash"), &codex);
    let (c, h) = (codex.display().to_string(), r.dir.join("hold.sh").display().to_string());
    r.tmux(&["respawn-pane", "-k", "-t", &p, &format!("exec {c} {h}")]);
    fake::settle(&r.sock, &p, "codex", &[&c, &h]);
    refused(&p, &[], format!("{p} is gone or runs no claude, so there is nothing to restart"));
    r.tmux(&["set-option", "-g", "@cockpit_agents_glob", "|claude|"]);

    // its claude ended while the question was open: the pane runs a shell, its options kept
    r.tmux(&["respawn-pane", "-k", "-t", &p, "exec sleep 300"]);
    refused(&p, &[], format!("{p} is gone or runs no claude, so there is nothing to restart"));
}

/// #2671: `resume restart` takes a pane id, then a plain `--yes` or any of `--yes=text`,
/// `--yes=background` and `--yes=dropped`, each at most once, and nothing else: no `--seen`, which
/// is the switch's. None of these reads tmux.
#[test]
fn restart_takes_a_pane_then_yes() {
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
            .arg("resume")
            .args(args)
            .env("COCKPIT_TMUX", "/nonexistent/zz-tmux")
            .output()
            .unwrap();
        out.status.code()
    };
    // #2671: a --seen that is not a pane's process, /, and a session id
    let (long, no_pid, hex_pid) = (format!("12/{ID}x"), format!("/{ID}"), format!("1a/{ID}"));
    for args in [
        &["restart"][..],
        &["restart", "5"],
        &["restart", "%5", "--seen"],
        &["restart", "%5", "--seen", ID],
        &["restart", "%5", "--seen", ID, "--yes"],
        &["restart", "%5", "--seen", long.as_str()],
        &["restart", "%5", "--seen", no_pid.as_str()],
        &["restart", "%5", "--seen", hex_pid.as_str()],
        &["restart", "%5", "--seen", "12/"],
        &["restart", "%5", "--yes", "--seen", ID],
        &["restart", "%5", "--yes", "--yes"],
        &["restart", "%5", "--yes", "--yes=dropped"],
        &["restart", "%5", "--yes=dropped", "--yes=dropped"],
        &["restart", "%5", "--now"],
        &["restart", "%5", "--yes=now"],
    ] {
        assert_eq!(run(args), Some(2), "{args:?}");
    }
}
