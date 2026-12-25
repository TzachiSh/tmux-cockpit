//! `cockpit-tui layout save|list|plan|restore` (#1691) on a real tmux, a private `-L` server,
//! never the user's: the binary reads the server through `COCKPIT_TMUX` and writes under its
//! own `XDG_STATE_HOME`.
mod fake;

use cockpit_tui::hook::ABI;
use serde_json::{Value, json};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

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
        let sock = format!("cockpit-layout-{tag}-{}", std::process::id());
        let dir = std::env::temp_dir().join(&sock);
        let _ = std::fs::remove_dir_all(&dir);
        // "n\nl": a folder whose name the board's read cannot carry whole
        for d in ["a", "c", "s", "state", "n\nl"] {
            std::fs::create_dir_all(dir.join(d)).ok()?;
        }
        let dir = dir.canonicalize().ok()?;
        let mut r = Rig {
            server: fake::Server::new(&sock),
            sock,
            dir,
        };
        let a = r.dir.join("a");
        let ok = r.server.start(|c| {
            c.args(["new-session", "-d", "-s", "alpha", "-c"]).arg(&a).arg("sleep 300");
        });
        if ok {
            r.list_agents();
            // every row's save reads alpha's pane
            fake::folders(&r.sock, "=alpha");
        }
        ok.then_some(r)
    }

    /// The agent list cockpit.tmux sets: a pane is Claude Code's only if it names claude (#1359).
    /// A server started again has none, and a save, a plan or a restore refuses there (#2066).
    fn list_agents(&self) {
        self.tmux(&["set-option", "-g", "@cockpit_agents_glob", "|claude|"]);
    }

    fn tmux(&self, args: &[&str]) -> String {
        let out = Command::new("tmux").args(["-L", &self.sock]).args(args).output().unwrap();
        String::from_utf8_lossy(&out.stdout).trim_end().to_string()
    }

    /// A pane made by `new` running a copy of bash named `name`, so tmux reports that name,
    /// with `extra` after its `-c` string; waited for until its process runs so.
    fn pane(&self, new: &[&str], name: &str, cwd: &str, extra: &[&str]) -> (String, Vec<String>) {
        let bin = self.dir.join(name);
        fake::copy_exec(Path::new("/bin/bash"), &bin);
        // exec: a default shell that is dash forks the last command instead (#895)
        let cmd = format!("exec {} -c 'sleep 300; :' {}", bin.display(), extra.join(" "));
        let d = self.dir.join(cwd).display().to_string();
        let mut args = new.to_vec();
        args.extend(["-d", "-P", "-F", "#{pane_id}", "-c", &d, &cmd]);
        let pane = self.tmux(&args);
        let mut argv = fake::started(&bin);
        argv.extend(extra.iter().map(|s| s.to_string()));
        fake::settle(&self.sock, &pane, name, &argv.iter().map(String::as_str).collect::<Vec<_>>());
        (pane, argv)
    }

    fn layout(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
            .arg("layout")
            .args(args)
            .env("COCKPIT_TMUX", format!("tmux -L {}", self.sock))
            .env("XDG_STATE_HOME", self.dir.join("state"))
            .env_remove("TMUX")
            .output()
            .unwrap()
    }

    fn saves(&self) -> Vec<PathBuf> {
        let d = self.dir.join("state/tmux-cockpit/layouts");
        let mut v: Vec<PathBuf> = std::fs::read_dir(d).unwrap().map(|e| e.unwrap().path()).collect();
        v.sort();
        v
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

#[test]
fn a_save_of_a_live_server_keeps_each_pane_its_folder_its_name_and_what_it_runs() {
    let Some(r) = Rig::start("save") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    // a second pane beside the first, in the folder the read cannot carry whole
    let n = r.dir.join("n\nl").display().to_string();
    r.tmux(&["split-window", "-d", "-t", "alpha:0", "-c", &n, "sleep 300"]);
    r.tmux(&["rename-window", "-t", "alpha:0", "main"]);
    // a flag a resume needs again, and two it does not: the model, which Claude restores, and the
    // bypass, which is only noted
    let add = r.dir.join("s").display().to_string();
    let flags = ["--model", "opus", "--add-dir", add.as_str(), "--dangerously-skip-permissions"];
    let (claude, _) = r.pane(&["new-window", "-t", "alpha:"], "claude", "c", &flags);
    // the hooks' marks: the session id, so the config dir they saw counts (#2003), and the folder
    // the session started in, before a cd took the pane to c
    let start = r.dir.join("a").display().to_string();
    for (opt, val) in [
        ("@panestate", "idle"),
        ("@cockpit_session", ID),
        ("@cockpit_cfg", "/x/.claude-work"),
        ("@cockpit_role", "api"),
        ("@cockpit_resume_dir", start.as_str()),
    ] {
        r.tmux(&["set-option", "-p", "-t", &claude, opt, val]);
    }
    // hooks that saw no config dir: the account is unknown, never the default
    let (unseen, _) = r.pane(&["new-window", "-t", "alpha:"], "claude", "c", &[]);
    for (opt, val) in [("@panestate", "idle"), ("@cockpit_cfg_unseen", "1")] {
        r.tmux(&["set-option", "-p", "-t", &unseen, opt, val]);
    }
    // tmux names this pane claude by its argv0, but the comm of its foreground job is sleep's, not
    // Claude Code's, as when a claude ends between tmux's read and the save's: no argv is kept
    let folder = r.dir.join("c").display().to_string();
    let job = "exec /bin/bash -c 'exec -a claude sleep 300'";
    let ended = r.tmux(&["new-window", "-d", "-P", "-F", "#{pane_id}", "-t", "alpha:", "-c", &folder, job]);
    fake::settle(&r.sock, &ended, "sleep", &["claude", "300"]);
    let (_, ssh_argv) = r.pane(&["new-session", "-s", "beta"], "ssh", "s", &["-p", "2222", "u@h"]);

    fake::folders(&r.sock, "=alpha");
    let out = r.layout(&["save"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let said = text(&out.stdout);
    assert!(said.ends_with(": 2 sessions, 5 windows, 6 panes (3 claude, 1 ssh)\n"), "{said}");
    let saves = r.saves();
    assert_eq!(saves.len(), 1);
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&saves[0]).unwrap()).unwrap();
    let s = &v["sessions"];
    assert_eq!((s[0]["name"].as_str(), s[1]["name"].as_str()), (Some("alpha"), Some("beta")));
    let first = &s[0]["windows"][0];
    assert_eq!((&first["index"], &first["name"]), (&json!(0), &json!("main")));
    // renamed by hand above; the others tmux names after their program
    let (a, b) = (&s[0]["windows"], &s[1]["windows"]);
    let auto: Vec<&Value> = [&a[0], &a[1], &a[2], &a[3], &b[0]].iter().map(|w| &w["auto_name"]).collect();
    assert_eq!(auto, [&json!(false), &json!(true), &json!(true), &json!(true), &json!(true)]);
    let p = &first["panes"];
    assert_eq!((&p[0]["index"], &p[1]["index"]), (&json!(0), &json!(1)));
    assert_eq!((&p[0]["cwd"], &p[1]["cwd"]), (&json!(r.dir.join("a")), &Value::Null));
    assert_eq!(p[0]["run"], Value::Null);
    assert!(first["layout"].as_str().is_some_and(|l| !l.is_empty()), "{first}");
    // an argv is the foreground job's, read from /proc; with no /proc it cannot be read
    let proc = Path::new("/proc/self").is_dir();
    let c = &s[0]["windows"][1]["panes"][0];
    assert_eq!(c["cwd"], json!(r.dir.join("c")));
    assert_eq!(c["role"], "api");
    let unread = json!({ "session": null, "config": null, "dir": null,
                         "args": null, "args_fault": "its flags could not be read", "left_out": [] });
    let read = |args: Value, left_out: Value| {
        if proc {
            (args, Value::Null, left_out)
        } else {
            (Value::Null, unread["args_fault"].clone(), json!([]))
        }
    };
    let (args, fault, left_out) = read(json!(["--add-dir", add]), json!(["bypassPermissions"]));
    let run = json!({ "claude": { "session": ID, "config": "/x/.claude-work", "dir": start,
                                  "args": args, "args_fault": fault, "left_out": left_out } });
    assert_eq!(c["run"], run);
    // no flags: the copy of bash runs with -c and its script alone
    let (args, fault, left_out) = read(json!([]), json!([]));
    let u = &s[0]["windows"][2]["panes"][0];
    let run = json!({ "claude": { "session": null, "config": null, "dir": null,
                                  "args": args, "args_fault": fault, "left_out": left_out } });
    assert_eq!(u["run"], run);
    let e = &s[0]["windows"][3]["panes"][0];
    assert_eq!(e["run"], json!({ "claude": unread }));
    let argv = if proc { json!(ssh_argv) } else { Value::Null };
    assert_eq!(s[1]["windows"][0]["panes"][0]["run"], json!({ "ssh": { "argv": argv } }));

    let name = saves[0].file_name().unwrap().to_string_lossy().into_owned();
    let again = r.layout(&["save"]);
    assert_eq!(text(&again.stdout), format!("same as {name}\n"), "{}", text(&again.stderr));
    assert_eq!(r.saves().len(), 1);

    let list = text(&r.layout(&["list"]).stdout);
    assert!(list.starts_with(&format!("{name}\tmanual\t")), "{list}");
    assert_eq!(list.lines().count(), 1);
}

/// A save that cannot be written leaves the good save as it was, and the list still offers it.
/// The folder stays writable, so a save that took the good one out first would lose it here: the
/// write itself fails, a file-size limit of 0 with SIGXFSZ ignored, as tests/run.sh's feed row
/// does. The limit holds for root too.
#[test]
fn a_save_that_cannot_be_written_leaves_the_good_save_whole() {
    let Some(r) = Rig::start("unwritten") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let good = r.layout(&["save"]);
    assert!(good.status.success(), "{}", text(&good.stderr));
    let file = r.saves().remove(0);
    let name = file.file_name().unwrap().to_string_lossy().into_owned();
    let bytes = std::fs::read(&file).unwrap();
    // another layout, so the next save is no `same as`
    r.tmux(&["rename-window", "-t", "alpha", "renamed"]);
    let failed = Command::new("sh")
        .args([
            "-c",
            "ulimit -f 0; trap '' XFSZ; exec \"$@\"",
            "sh",
            env!("CARGO_BIN_EXE_cockpit-tui"),
        ])
        .args(["layout", "save"])
        .env("COCKPIT_TMUX", format!("tmux -L {}", r.sock))
        .env("XDG_STATE_HOME", r.dir.join("state"))
        .env_remove("TMUX")
        .output()
        .unwrap();
    assert_eq!(failed.status.code(), Some(1), "{}", text(&failed.stdout));
    let said = text(&failed.stderr);
    assert!(said.contains("cockpit-tui: layout: cannot write "), "{said}");
    assert_eq!(r.saves(), vec![file.clone()], "no new save and no temp file left");
    assert_eq!(std::fs::read(&file).unwrap(), bytes, "the good save, byte for byte");
    let list = text(&r.layout(&["list"]).stdout);
    assert!(list.starts_with(&format!("{name}\tmanual\t")), "{list}");
    assert_eq!(list.lines().count(), 1, "{list}");
}

/// #1691: tmux names this pane claude by its argv0, but the foreground job is another agent, one
/// on the agent list, started with a flag that a save keeps for Claude Code. Its argv is not
/// saved as Claude Code's: the pane has a reason in place of its flags.
#[test]
fn another_agents_argv_is_not_saved_as_claudes() {
    let Some(r) = Rig::start("other") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    r.tmux(&["set-option", "-g", "@cockpit_agents_glob", "|claude|codex|"]);
    let codex = r.dir.join("codex");
    fake::copy_exec(Path::new("/bin/bash"), &codex);
    let (c, s) = (r.dir.join("c").display().to_string(), r.dir.join("s").display().to_string());
    let job = format!(
        "exec /bin/bash -c 'exec -a claude {} -c \"sleep 300; :\" --add-dir {s}'",
        codex.display()
    );
    let pane = r.tmux(&["new-window", "-d", "-P", "-F", "#{pane_id}", "-t", "alpha:", "-c", &c, &job]);
    fake::settle(&r.sock, &pane, "codex", &["claude", "-c", "sleep 300; :", "--add-dir", &s]);
    let out = r.layout(&["save"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&r.saves()[0]).unwrap()).unwrap();
    let run = &v["sessions"][0]["windows"][1]["panes"][0]["run"]["claude"];
    assert_eq!(
        (&run["args"], &run["args_fault"]),
        (&Value::Null, &json!("its flags could not be read")),
        "{v}"
    );
}

/// The folder is made and held before tmux is read, so it is there, with no save in it. The
/// save's record cannot be kept either, and a line before the refusal says so, in tmux's words.
#[test]
fn with_no_server_the_save_is_refused_and_writes_no_save() {
    let Some(r) = Rig::start("none") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let out = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["layout", "save"])
        .env("COCKPIT_TMUX", format!("tmux -L {}-none", r.sock))
        .env("XDG_STATE_HOME", r.dir.join("state"))
        .env_remove("TMUX")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let said = text(&out.stderr);
    let (record, refusal) = said.split_once('\n').unwrap_or_default();
    let unkept = "cockpit-tui: layout: the record of this save was not kept in @cockpit_layout_last: ";
    assert!(record.starts_with(unkept) && record.len() > unkept.len(), "{said}");
    assert_eq!(refusal, "cockpit-tui: layout: tmux is not reachable\n");
    assert_eq!(r.saves(), Vec::<PathBuf>::new());
}

/// Without the agent list a claude with no @panestate would be saved as a shell, so a tmux that
/// lists the panes but fails the list's read refuses the save.
#[test]
fn with_the_agent_list_unread_the_save_is_refused() {
    let Some(r) = Rig::start("noglob") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let stub = r.dir.join("tmux-stub");
    // the save's record takes: its outcome names the option too. The server's start, its
    // restore decision and its kept count are read first, before the panes (#1691 task 6). That
    // read and the listing's one whole row are each ended by \037 and the server's pid, so
    // neither is a cut (#2718, #2747).
    fake::stub_tmux(
        &stub,
        "case \"$*\" in set-option*) ;; *list-panes*) printf '1\\037row\\0374242\\n' ;; *start_time*) printf '1\\0371\\037\\0374242\\n' ;; *@cockpit_agents_glob*) exit 1 ;; esac\n",
    );
    let out = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["layout", "save"])
        .env("COCKPIT_TMUX", &stub)
        .env("XDG_STATE_HOME", r.dir.join("state"))
        .env_remove("TMUX")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let why = "tmux did not answer the read of the agent list, @cockpit_agents_glob";
    assert_eq!(text(&out.stderr), format!("cockpit-tui: layout: {why}\n"));
    assert_eq!(r.saves(), Vec::<PathBuf>::new());
}

/// #2066: an empty agent list, as on a server where cockpit.tmux never ran, is no list either: a
/// claude whose hooks cleared its @panestate would be saved as a shell, and a restore would miss
/// it running. The save, the plan and the restore refuse, and the refusal says how to fix it. A
/// timed save exits 0, as run-shell -b shows a client any other exit, and its record keeps the
/// reason. The first save, made while the list is set, is the one the plan reads.
#[test]
fn with_the_agent_list_empty_the_save_the_plan_and_the_restore_are_refused() {
    let Some(r) = Rig::start("emptyglob") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let first = r.layout(&["save"]);
    assert!(first.status.success(), "{}", text(&first.stderr));
    r.tmux(&["set-option", "-gu", "@cockpit_agents_glob"]);
    // decided, so the timed save does not skip before it reads the panes
    r.tmux(&["set-option", "-g", "@cockpit_restore_decided", "1"]);
    let why = "the agent list, @cockpit_agents_glob, is empty: cockpit.tmux sets it, so load the plugin in the tmux config";
    for args in [&["save"][..], &["plan", "latest"], &["restore", "latest"]] {
        let out = r.layout(args);
        assert_eq!(
            (out.status.code(), text(&out.stderr)),
            (Some(1), format!("cockpit-tui: layout: {why}\n")),
            "{args:?}"
        );
    }
    let timed = r.layout(&["save", "--auto", "timer"]);
    assert_eq!(timed.status.code(), Some(0), "{}", text(&timed.stderr));
    let last = r.tmux(&["show-option", "-gqv", "@cockpit_layout_last"]);
    assert_eq!(
        last.split_once('\t').map(|(_, kept)| kept),
        Some(format!("timer\tfailed: {why}").as_str())
    );
    assert_eq!(r.saves().len(), 1, "no save past the first");
}

/// #1849: a refusal is one line on stderr, whatever tmux said: a tmux that fails each call with
/// two lines shows them escaped.
#[test]
fn tmuxs_words_stay_on_the_refusals_line() {
    let Some(r) = Rig::start("words") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let stub = r.dir.join("tmux-stub");
    fake::stub_tmux(&stub, "printf 'bad\\nserver\\n' >&2\nexit 1\n");
    for args in [&["plan", "latest"][..], &["restore", "latest"], &["last"]] {
        let out = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
            .arg("layout")
            .args(args)
            .env("COCKPIT_TMUX", &stub)
            .env("XDG_STATE_HOME", r.dir.join("state"))
            .env_remove("TMUX")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        let why = r"tmux is not reachable: bad\nserver";
        assert_eq!(text(&out.stderr), format!("cockpit-tui: layout: {why}\n"), "{args:?}");
    }
}

/// A save's plan against the live server: a window killed since the save is restored, the one
/// still there is called so; with no server the plan is refused.
#[test]
fn plan_previews_a_save_against_the_live_server() {
    let Some(r) = Rig::start("plan") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let a = r.dir.join("a").display().to_string();
    r.tmux(&["new-window", "-d", "-t", "alpha:1", "-c", &a, "sleep 300"]);
    fake::folders(&r.sock, "=alpha");
    let saved = r.layout(&["save"]);
    assert!(saved.status.success(), "{}", text(&saved.stderr));
    r.tmux(&["kill-window", "-t", "alpha:1"]);
    let out = r.layout(&["plan", "latest"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(
        text(&out.stdout),
        format!(
            "alpha:0.0  already there\nalpha:1.0  restore: shell in {a}\n\
             restore 1 of 2 panes, 1 already there or running, 0 fail\n"
        )
    );
    let none = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["layout", "plan", "latest"])
        .env("COCKPIT_TMUX", format!("tmux -L {}-none", r.sock))
        .env("XDG_STATE_HOME", r.dir.join("state"))
        .env_remove("TMUX")
        .output()
        .unwrap();
    assert_eq!(none.status.code(), Some(1));
    assert_eq!(text(&none.stderr), "cockpit-tui: layout: no tmux server running\n");
}

/// A save of window `alpha:1`, a Claude pane with @panestate set whose @cockpit_session holds
/// `session`: the pane and the save.
fn save_claude_holding(r: &Rig, session: &str) -> (String, PathBuf) {
    let (claude, _) = r.pane(&["new-window", "-t", "alpha:"], "claude", "c", &[]);
    for (opt, val) in [("@panestate", "idle"), ("@cockpit_session", session)] {
        r.tmux(&["set-option", "-p", "-t", &claude, opt, val]);
    }
    let saved = r.layout(&["save"]);
    assert!(saved.status.success(), "{}", text(&saved.stderr));
    (claude, r.saves().remove(0))
}

/// #2048: a save keeps no @cockpit_session that is no session id. A Claude pane's is `null`.
#[test]
fn a_claude_panes_session_that_is_no_session_id_is_saved_as_null() {
    let Some(r) = Rig::start("nullid") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let (_, file) = save_claude_holding(&r, "x");
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    let run = &v["sessions"][0]["windows"][1]["panes"][0]["run"]["claude"];
    assert_eq!(run.get("session"), Some(&Value::Null), "{v}");
}

/// #2048: a save edited by hand names the session `x`, and the live Claude pane's
/// @cockpit_session holds `x` too. That is no session id, so no session runs in the pane
/// (`data::session_runs`). The window is there with no claude x in it.
#[test]
fn a_saved_session_that_is_no_session_id_is_no_claude_in_a_window_there() {
    let Some(r) = Rig::start("noid") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let (_, file) = save_claude_holding(&r, "x");
    let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    v["sessions"][0]["windows"][1]["panes"][0]["run"]["claude"]["session"] = json!("x");
    std::fs::write(&file, v.to_string()).unwrap();
    let out = r.layout(&["plan", "latest"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let plan = text(&out.stdout);
    assert_eq!(plan.lines().nth(1), Some("alpha:1.0  already there, no claude x in it"), "{plan}");
}

/// #2048: a pane that runs claude, off the agent list and with no @panestate, is no agent's to
/// the board. Its session id runs in no claude, so the window is there with no claude in it.
#[test]
fn a_claude_off_the_agent_list_is_no_claude_in_a_window_there() {
    let Some(r) = Rig::start("offlist") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let (claude, _) = save_claude_holding(&r, ID);
    r.tmux(&["set-option", "-p", "-u", "-t", &claude, "@panestate"]);
    r.tmux(&["set-option", "-g", "@cockpit_agents_glob", "|codex|"]);
    let out = r.layout(&["plan", "latest"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let plan = text(&out.stdout);
    assert_eq!(
        plan.lines().nth(1),
        Some("alpha:1.0  already there, no claude 0b5e7c1a in it"),
        "{plan}"
    );
}

/// #2050: a claude off the agent list that its hooks mark (`@panestate`) is the board's agent, so
/// its session runs and a save keeps the id.
#[test]
fn a_claude_off_the_agent_list_that_its_hooks_mark_saves_its_session() {
    let Some(r) = Rig::start("offsave") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    r.tmux(&["set-option", "-g", "@cockpit_agents_glob", "|codex|"]);
    let (_, file) = save_claude_holding(&r, ID);
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    let run = &v["sessions"][0]["windows"][1]["panes"][0]["run"]["claude"];
    assert_eq!(run.get("session"), Some(&json!(ID)), "{v}");
}

/// #2159: a claude the agent list leaves out (`|codex|`), whose hooks never ran: no @panestate, its
/// command claude, and Claude Code's version-shaped title in its process tree. The save takes the
/// pane for Claude Code by the board's own test, the tree included, and keeps its session. The
/// save's `is_claude` also wants the pane's command to be Claude Code's (`agentid::claude_cmd`), so
/// a wrapper's pane, whose command is the wrapper's, still saves as no claude. The tree is
/// read through `ps` here, as where /proc cannot be walked, and the `ps` logs each call: one
/// serves the save's whole list, whose first pane, the session's, is walked too.
#[test]
fn a_claude_found_by_its_process_tree_is_saved_with_its_session() {
    let Some(r) = Rig::start("tree") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    r.tmux(&["set-option", "-g", "@cockpit_agents_glob", "|codex|"]);
    let (claude, _) = r.pane(&["new-window", "-t", "alpha:"], "claude", "c", &[]);
    r.tmux(&["set-option", "-p", "-t", &claude, "@cockpit_session", ID]);
    let pid = r.tmux(&["display-message", "-p", "-t", &claude, "#{pane_pid}"]);
    let (bin, calls) = (r.dir.join("bin"), r.dir.join("ps-calls"));
    std::fs::create_dir_all(&bin).unwrap();
    let ps = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\necho '4999999 {pid} 2.1.300'\n",
        calls.display()
    );
    fake::write_exec(&bin.join("ps"), &ps);
    let out = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["layout", "save"])
        .env("COCKPIT_TMUX", format!("tmux -L {}", r.sock))
        .env("XDG_STATE_HOME", r.dir.join("state"))
        .env("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default()))
        .env("COCKPIT_PROC_DIR", r.dir.join("noproc"))
        .env_remove("TMUX")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    let said = text(&out.stdout);
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&r.saves()[0]).unwrap()).unwrap();
    let session = &v["sessions"][0]["windows"][1]["panes"][0]["run"]["claude"]["session"];
    let asked = std::fs::read_to_string(&calls).unwrap_or_default();
    assert_eq!(
        (
            said.ends_with(": 1 sessions, 2 windows, 2 panes (1 claude, 0 ssh)\n"),
            session,
            asked.as_str()
        ),
        (true, &json!(ID), "-axww -o pid=,ppid=,comm=\n"),
        "{said}{v}"
    );
}

/// #2050: the saved window, named `work` by hand in the save, has no live window of that name, so
/// the plan adds it, while its claude, off the agent list and marked by its hooks, runs the
/// session in the window moved to 9. The conversation runs already (`resume::running`), so the
/// plan makes its pane a shell. A window tmux names would match that window by its claude (#2453),
/// so the save names this one by hand.
#[test]
fn a_marked_claude_off_the_agent_list_runs_already_for_an_added_window() {
    let Some(r) = Rig::start("offadd") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let (claude, file) = save_claude_holding(&r, ID);
    let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    v["sessions"][0]["windows"][1]["name"] = json!("work");
    v["sessions"][0]["windows"][1]["auto_name"] = json!(false);
    std::fs::write(&file, v.to_string()).unwrap();
    r.tmux(&["move-window", "-s", "alpha:1", "-t", "alpha:9"]);
    r.tmux(&["set-option", "-g", "@cockpit_agents_glob", "|codex|"]);
    let out = r.layout(&["plan", "latest"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let plan = text(&out.stdout);
    let c = r.dir.join("c").display().to_string();
    let want = format!("alpha:1.0  already running in {claude}: claude 0b5e7c1a, a shell in {c}");
    assert_eq!(plan.lines().nth(1), Some(want.as_str()), "{plan}");
}

/// #2453: the saved window, which tmux names, moved to 9 since the save, and its claude, off the
/// agent list and marked by its hooks, runs the session there. The plan matches it by that
/// claude, wherever it is now: it is there, and nothing is added.
#[test]
fn an_automatic_window_moved_since_the_save_is_matched_by_its_claude() {
    let Some(r) = Rig::start("movedin") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    save_claude_holding(&r, ID);
    r.tmux(&["move-window", "-s", "alpha:1", "-t", "alpha:9"]);
    r.tmux(&["set-option", "-g", "@cockpit_agents_glob", "|codex|"]);
    let out = r.layout(&["plan", "latest"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let plan = text(&out.stdout);
    assert_eq!(plan.lines().nth(1), Some("alpha:1.0  already there"), "{plan}");
}

/// `<projects>/<slug>`: Claude Code's folder for a session started in `cwd`, every byte outside
/// `[A-Za-z0-9-]` a `-` (the rule `data::transcript` reads by).
fn transcript(account: &Path, cwd: &Path) -> PathBuf {
    let slug: String = cwd
        .display()
        .to_string()
        .bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b == b'-' { b as char } else { '-' })
        .collect();
    account.join("projects").join(slug).join(format!("{ID}.jsonl"))
}

/// A save, the server killed, a fresh one: under `COCKPIT_READONLY` the restore makes nothing;
/// then it brings back each session, window and pane, its folder, name (one tmux would read as
/// a format) and role, and Claude Code resumed under its account, in the folder its session
/// started in and not the pane's own, with the flags it was started with, a flag of many values
/// written again before each value after the first (#1980). A second restore finds
/// everything there; a folder gone since the save fails its pane alone.
#[test]
fn a_saved_layout_comes_back_into_a_fresh_server() {
    let Some(mut r) = Rig::start("restore") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let (a, s, acct) = (r.dir.join("a"), r.dir.join("s"), r.dir.join("acct"));
    let ts = transcript(&acct, &s);
    std::fs::create_dir_all(ts.parent().unwrap()).unwrap();
    std::fs::write(&ts, "").unwrap();
    let (a_s, s_s, acct_s) = (a.display().to_string(), s.display().to_string(), acct.display().to_string());
    // in c, after a session that started in s. tmux reads -n as a format: `##api` names the
    // window `#api`
    let mut flags = vec!["--add-dir", a_s.as_str()];
    flags.extend("--tools Edit Foo-bar Baz-qux --allowedTools Read Foo-bar Baz-qux".split(' '));
    let words = format!(
        "--add-dir {a_s} --tools Edit --tools Foo-bar --tools Baz-qux --allowedTools Read --allowedTools Foo-bar --allowedTools Baz-qux"
    );
    let (claude, _) = r.pane(&["new-session", "-s", "w", "-n", "##api"], "claude", "c", &flags);
    for (opt, val) in [
        ("@panestate", "idle"),
        ("@cockpit_session", ID),
        ("@cockpit_cfg", &acct_s),
        ("@cockpit_role", "api"),
        ("@cockpit_resume_dir", &s_s),
    ] {
        r.tmux(&["set-option", "-p", "-t", &claude, opt, val]);
    }
    r.tmux(&["new-window", "-d", "-t", "w:1", "-c", &a_s, "sleep 300"]);
    r.tmux(&["split-window", "-d", "-t", "w:1", "-c", &a_s, "sleep 300"]);
    fake::folders(&r.sock, "=w");
    let saved = r.layout(&["save"]);
    assert!(saved.status.success(), "{}", text(&saved.stderr));

    // a fresh server; `claude-stub`, the restore's COCKPIT_CLAUDE, says what it ran with, marks
    // its pane with its session, its last word, as the SessionStart hook does (`cockpit-tui hook
    // session`), which the restore waits for, then runs on as a process named claude, as
    // the board's agent test reads a pane. It is found on the PATH of the restore: a new
    // session's panes get the environment of the client that makes it, as `tm` run from the
    // user's shell gives them its PATH
    let (bin, real) = (r.dir.join("bin"), r.dir.join("real"));
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&real).unwrap();
    fake::copy_exec(Path::new("/bin/bash"), &real.join("claude"));
    let ran = r.dir.join("claude.ran");
    fake::write_exec(
        &bin.join("claude-stub"),
        &format!(
            "#!/bin/sh\nprintf '%s|%s\\n' \"$CLAUDE_CONFIG_DIR\" \"$*\" > '{}'\nfor id; do :; done\n\
             tmux set-option -p -t \"$TMUX_PANE\" @cockpit_session \"$id\"\nexec '{}' -c 'sleep 300; :'\n",
            ran.display(),
            real.join("claude").display()
        ),
    );
    let fresh = |r: &mut Rig| {
        r.server.stop();
        assert!(r.server.start(|c| {
            c.args(["new-session", "-d", "-s", "keep", "-c"]).arg(&a).arg("sleep 300");
        }));
        r.tmux(&["set-option", "-g", "@cockpit_agents_glob", "|claude|"]);
    };
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
    let command = |r: &Rig| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"));
        c.args(["layout", "restore", "latest"])
            .env("COCKPIT_TMUX", format!("tmux -L {}", r.sock))
            .env("XDG_STATE_HOME", r.dir.join("state"))
            .env("PATH", &path)
            .env_remove("TMUX")
            .env_remove("COCKPIT_READONLY")
            .env("COCKPIT_CLAUDE", "claude-stub");
        c
    };
    let restore = |r: &Rig| command(r).output().unwrap();
    fresh(&mut r);
    let ro = command(&r).env("COCKPIT_READONLY", "1").output().unwrap();
    assert_eq!(
        (ro.status.code(), text(&ro.stderr)),
        (
            Some(1),
            "cockpit-tui: layout: COCKPIT_READONLY is set: nothing restored\n".to_string()
        )
    );
    assert_eq!(r.tmux(&["list-sessions", "-F", "#{session_name}"]), "keep");
    let act = r.dir.join("act");
    let out = command(&r).env("COCKPIT_ACTION", &act).output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{}{}", text(&out.stderr), text(&out.stdout));
    // the save's first session, for `tm` to attach to
    let alpha = r.tmux(&["display-message", "-p", "-t", "=alpha:", "#{session_id}"]);
    assert_eq!(std::fs::read_to_string(&act).unwrap(), format!("switch {alpha}\n"));
    assert_eq!(text(&out.stderr), "starting Claude 1 of 1: w:0.0\n", "one Claude, started and seen");
    assert_eq!(
        text(&out.stdout),
        format!(
            "alpha:0.0  restored: shell in {a_s}\n\
             w:0.0  restored: claude 0b5e7c1a ({acct_s}) {words} in {s_s}\n\
             w:1.0  restored: shell in {a_s}\n\
             w:1.1  restored: shell in {a_s}\n\
             restored 4 of 4 panes, 0 already there or running, 0 failed\n"
        )
    );
    let windows = r.tmux(&[
        "list-windows",
        "-t",
        "=w:",
        "-F",
        "#{window_index} #{window_name} #{automatic-rename}",
    ]);
    let windows: Vec<&str> = windows.lines().collect();
    assert_eq!((windows.len(), windows[0]), (2, "0 #api 0"), "{windows:?}");
    assert!(windows[1].starts_with("1 ") && windows[1].ends_with(" 1"), "{windows:?}");
    let pane = |t: &str, f: &str| r.tmux(&["display-message", "-p", "-t", t, f]);
    assert_eq!(pane("=w:0.0", "#{pane_current_path}|#{@cockpit_role}"), format!("{s_s}|api"));
    fake::folders(&r.sock, "=w");
    assert_eq!(
        r.tmux(&["list-panes", "-t", "=w:1", "-F", "#{pane_current_path}"]),
        format!("{a_s}\n{a_s}")
    );
    let mut said = String::new();
    for _ in 0..50 {
        said = std::fs::read_to_string(&ran).unwrap_or_default();
        if !said.is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert_eq!(said, format!("{acct_s}|{words} --resume {ID}\n"));
    let mut runs = String::new();
    for _ in 0..50 {
        runs = pane("=w:0.0", "#{pane_current_command}");
        if runs == "claude" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert_eq!(runs, "claude");

    // the resumed claude marked its pane; everything is there
    let again = restore(&r);
    assert_eq!(again.status.code(), Some(0), "{}", text(&again.stderr));
    assert_eq!(
        text(&again.stdout),
        "alpha:0.0  already there\nw:0.0  already there\nw:1.0  already there\nw:1.1  already there\n\
         restored 0 of 4 panes, 4 already there or running, 0 failed\n"
    );

    // a folder gone since the save: that pane fails, its window with it, the rest is restored
    fresh(&mut r);
    std::fs::remove_dir_all(&s).unwrap();
    let part = restore(&r);
    assert_eq!(part.status.code(), Some(3), "{}", text(&part.stderr));
    let lines = text(&part.stdout);
    let gone = format!("w:0.0  failed: folder gone: {s_s} (claude 0b5e7c1a ({acct_s}) {words})\n");
    assert!(lines.contains(&gone), "{lines}");
    assert!(lines.contains("w:0    failed: no pane restored\n"), "{lines}");
    assert!(
        lines.ends_with("restored 3 of 4 panes, 0 already there or running, 1 failed\n"),
        "{lines}"
    );
}

/// #1795: tmux reads an argument that ends in `;` as the end of its command, and the restore hands
/// it a session's name with `-s`, a window's with `-n` and a folder with `-c`. A session, a window
/// and a folder named so come back whole: new-session, split-window and new-window each start
/// their pane in that folder, and the names are the saved ones.
#[test]
fn a_session_window_and_folder_that_end_in_a_semicolon_come_back() {
    let Some(mut r) = Rig::start("semi") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let x = r.dir.join("x;");
    std::fs::create_dir_all(&x).unwrap();
    let (a, x_s) = (r.dir.join("a"), x.display().to_string());
    // this test's own tmux calls write each trailing `;` as `\;`, which tmux reads as `;`
    let at = format!("{}\\;", r.dir.join("x").display());
    r.tmux(&["new-session", "-d", "-s", r"s\;", "-n", r"w\;", "-c", &at, "sleep 300"]);
    r.tmux(&["split-window", "-d", "-t", "=s;:0", "-c", &at, "sleep 300"]);
    r.tmux(&["new-window", "-d", "-t", "=s;:1", "-c", &at, "sleep 300"]);
    let panes = |r: &Rig| {
        let f = "#{window_index}.#{pane_index} #{pane_current_path}";
        r.tmux(&["list-panes", "-s", "-t", r"=s\;", "-F", f])
    };
    let want = format!("0.0 {x_s}\n0.1 {x_s}\n1.0 {x_s}");
    fake::folders(&r.sock, r"=s\;");
    assert_eq!(panes(&r), want, "the server the save reads");
    let saved = r.layout(&["save"]);
    assert!(saved.status.success(), "{}", text(&saved.stderr));

    r.server.stop();
    assert!(r.server.start(|c| {
        c.args(["new-session", "-d", "-s", "keep", "-c"]).arg(&a).arg("sleep 300");
    }));
    r.tmux(&["set-option", "-g", "@cockpit_agents_glob", "|claude|"]);
    let out = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["layout", "restore", "latest"])
        .env("COCKPIT_TMUX", format!("tmux -L {}", r.sock))
        .env("XDG_STATE_HOME", r.dir.join("state"))
        .env_remove("TMUX")
        .env_remove("COCKPIT_READONLY")
        .output()
        .unwrap();
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{}{said}", text(&out.stderr));
    assert!(
        said.ends_with("restored 4 of 4 panes, 0 already there or running, 0 failed\n"),
        "{said}"
    );
    fake::folders(&r.sock, r"=s\;");
    assert_eq!(panes(&r), want);
    assert_eq!(
        r.tmux(&["display-message", "-p", "-t", "=s;:0", "#{window_name} #{automatic-rename}"]),
        "w; 0"
    );
}

/// #2076: tmux reads a pane's folder from the /proc cwd of the process that holds its terminal, and
/// reads it empty until it may read that cwd. A pane is held so: its bash runs from a copy it may
/// only execute, which the kernel marks not dumpable, so no other process of the user reads its
/// cwd. The wait runs out naming that pane, the second window's and not the active one, and ends
/// once the pane runs a program it can read, where its folder reads. A session tmux lists no pane
/// of is no answer either: the wait runs out saying so.
#[test]
fn a_folder_tmux_cannot_read_yet_is_waited_for() {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::PermissionsExt;
    if cockpit_tui::store::euid() == 0 {
        eprintln!("root reads every process's folder -- skipping");
        return;
    }
    let Some(r) = Rig::start("held") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let held = r.dir.join("held");
    fake::copy_exec(Path::new("/bin/bash"), &held);
    std::fs::set_permissions(&held, std::fs::Permissions::from_mode(0o111)).unwrap();
    let go = r.dir.join("go");
    let at = std::ffi::CString::new(go.as_os_str().as_bytes()).unwrap();
    // SAFETY: mkfifo takes a path and a mode.
    assert_eq!(unsafe { libc::mkfifo(at.as_ptr(), 0o600) }, 0);
    // held until a line comes through the fifo, then sleep, which it may read
    let script = format!("read _ < {}; exec sleep 300", go.display());
    let held_s = held.display().to_string();
    let a_s = r.dir.join("a").display().to_string();
    let job = format!("exec {held_s} -c '{script}'");
    let pane = r.tmux(&["new-window", "-d", "-P", "-F", "#{pane_id}", "-t", "alpha:", "-c", &a_s, &job]);
    fake::settle(&r.sock, &pane, "held", &[&held_s, "-c", &script]);
    let held_out = fake::folders_within(&r.sock, "=alpha", 25);
    std::fs::write(&go, "\n").unwrap();
    let why = "panes 1.0 of =alpha have no folder after 500 ms: tmux cannot read their process's cwd yet (#2076)";
    assert_eq!(held_out, Err(why.to_string()));
    fake::folders(&r.sock, "=alpha");
    let f = "#{window_index}.#{pane_index} #{pane_current_path}";
    assert_eq!(
        r.tmux(&["list-panes", "-s", "-t", "=alpha", "-F", f]),
        format!("0.0 {a_s}\n1.0 {a_s}")
    );
    // tmux lists no pane of a session that is not there, and that is no answer either
    assert_eq!(
        fake::folders_within(&r.sock, "=none", 2),
        Err("tmux listed no pane of =none in 40 ms (#2076)".to_string())
    );
}

/// #1908: tmux reads an argument that ends in `;` as the end of its command, and the restore hands
/// it a pane's name as the value of `set -p @cockpit_role`. The menu's Name this pane allows no `;`,
/// but a user's own set-option can put one last, and that name comes back whole.
#[test]
fn a_pane_name_that_ends_in_a_semicolon_comes_back() {
    let Some(mut r) = Rig::start("role-semi") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let a = r.dir.join("a");
    let a_s = a.display().to_string();
    r.tmux(&["new-session", "-d", "-s", "n", "-c", &a_s, "sleep 300"]);
    // this test's own tmux call writes the trailing `;` as `\;`, which tmux reads as `;`
    r.tmux(&["set-option", "-p", "-t", "=n:0.0", "@cockpit_role", r"api\;"]);
    let role = |r: &Rig| r.tmux(&["display-message", "-p", "-t", "=n:0.0", "#{@cockpit_role}"]);
    assert_eq!(role(&r), "api;", "the server the save reads");
    fake::folders(&r.sock, "=n");
    let saved = r.layout(&["save"]);
    assert!(saved.status.success(), "{}", text(&saved.stderr));

    r.server.stop();
    assert!(r.server.start(|c| {
        c.args(["new-session", "-d", "-s", "keep", "-c"]).arg(&a).arg("sleep 300");
    }));
    r.tmux(&["set-option", "-g", "@cockpit_agents_glob", "|claude|"]);
    let out = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["layout", "restore", "latest"])
        .env("COCKPIT_TMUX", format!("tmux -L {}", r.sock))
        .env("XDG_STATE_HOME", r.dir.join("state"))
        .env_remove("TMUX")
        .env_remove("COCKPIT_READONLY")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{}{}", text(&out.stderr), text(&out.stdout));
    assert_eq!(role(&r), "api;", "the restored pane's name");
}

/// #1796: a folder that can't be entered fails each kind of pane that would start in it, with
/// that reason: a shell, an ssh pane, a conversation to resume, whose account and transcript are
/// there, and the shell that stands in for a conversation that runs. Nothing is made for them.
#[test]
fn a_folder_that_cant_be_entered_fails_each_kind_of_pane() {
    const RUNS: &str = "1c2d3e4f-0000-4000-8000-000000000002";
    let Some(r) = Rig::start("shut") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let (a, s, acct) = (r.dir.join("a"), r.dir.join("s"), r.dir.join("acct"));
    let ts = transcript(&acct, &s);
    std::fs::create_dir_all(ts.parent().unwrap()).unwrap();
    std::fs::write(&ts, "").unwrap();
    let (live, _) = r.pane(&["new-window", "-t", "alpha:"], "claude", "c", &[]);
    r.tmux(&["set-option", "-p", "-t", &live, "@cockpit_session", RUNS]);
    let saved = r.layout(&["save"]);
    assert!(saved.status.success(), "{}", text(&saved.stderr));
    // that save, with one window of four panes in place of its sessions. Each pane was in s, the
    // first conversation started in s too, and the one that runs started in a
    let file = r.saves().remove(0);
    let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    let claude = |id: &str, dir: &Path| {
        json!({ "claude": { "session": id, "config": acct, "dir": dir,
                            "args": [], "args_fault": null, "left_out": [] } })
    };
    let ssh = json!({ "ssh": { "argv": ["sleep", "300"] } });
    let panes: Vec<Value> = [Value::Null, ssh, claude(ID, &s), claude(RUNS, &a)]
        .into_iter()
        .enumerate()
        .map(|(i, run)| json!({ "index": i, "cwd": s, "role": "", "run": run }))
        .collect();
    let layout = v["sessions"][0]["windows"][0]["layout"].clone();
    let window = json!({ "index": 0, "name": "w", "auto_name": true, "layout": layout, "panes": panes });
    v["sessions"] = json!([{ "name": "w", "windows": [window] }]);
    std::fs::write(&file, v.to_string()).unwrap();
    let Some(_shut) = fake::Shut::new(&s) else {
        return; // root enters every folder
    };
    let out = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["layout", "restore", "latest"])
        .env("COCKPIT_TMUX", format!("tmux -L {}", r.sock))
        .env("XDG_STATE_HOME", r.dir.join("state"))
        .env_remove("TMUX")
        .env_remove("COCKPIT_READONLY")
        // what a restore that did resume the conversation would run: it ends at once
        .env("COCKPIT_CLAUDE", "/bin/true")
        .output()
        .unwrap();
    let (why, acct) = (format!("folder can't be entered: {}", s.display()), acct.display());
    let want = format!(
        "w:0.0  failed: {why} (shell)\n\
         w:0.1  failed: {why} (sleep 300)\n\
         w:0.2  failed: {why} (claude 0b5e7c1a ({acct}))\n\
         w:0.3  failed: {why} (claude 1c2d3e4f ({acct}))\n\
         w:0    failed: no pane restored\n\
         restored 0 of 4 panes, 0 already there or running, 4 failed\n"
    );
    assert_eq!((out.status.code(), text(&out.stdout)), (Some(4), want), "{}", text(&out.stderr));
    let there = r.tmux(&["list-panes", "-a", "-F", "#{session_name}"]);
    assert_eq!(there, "alpha\nalpha", "nothing is made");
}

/// The restore of the latest save, run from `cwd` with `home` as its HOME.
fn restore_from(r: &Rig, cwd: &Path, home: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["layout", "restore", "latest"])
        .current_dir(cwd)
        .env("COCKPIT_TMUX", format!("tmux -L {}", r.sock))
        .env("XDG_STATE_HOME", r.dir.join("state"))
        .env("HOME", home)
        .env_remove("TMUX")
        .env_remove("COCKPIT_READONLY")
        .output()
        .unwrap()
}

/// #2689: a save that holds no folder for a pane, `null` or an empty folder, has it start in your
/// home folder, the restore's HOME, which the restore names to tmux: run from another folder,
/// tmux would start it there. So a window whose only pane had no folder comes back. Each line
/// and the counts say so, and the restore exits 0.
#[test]
fn a_window_whose_only_pane_had_no_folder_comes_back_in_your_home_folder() {
    let Some(r) = Rig::start("homeonly") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let (c, h) = (r.dir.join("c"), r.dir.join("h"));
    std::fs::create_dir_all(&h).unwrap();
    let saved = r.layout(&["save"]);
    assert!(saved.status.success(), "{}", text(&saved.stderr));
    // that save, with one session in place of its sessions: two windows of one shell pane each,
    // window 0's folder null and window 1's empty
    let file = r.saves().remove(0);
    let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    let layout = v["sessions"][0]["windows"][0]["layout"].clone();
    let pane0 = json!({ "index": 0, "cwd": null, "role": "", "run": null });
    let pane1 = json!({ "index": 0, "cwd": "", "role": "", "run": null });
    let w0 = json!({ "index": 0, "name": "w0", "auto_name": true, "layout": layout, "panes": [pane0] });
    let w1 = json!({ "index": 1, "name": "w1", "auto_name": true, "layout": layout, "panes": [pane1] });
    v["sessions"] = json!([{ "name": "w", "windows": [w0, w1] }]);
    std::fs::write(&file, v.to_string()).unwrap();
    let out = restore_from(&r, &c, &h);
    let h_s = h.display().to_string();
    let want = format!(
        "w:0.0  restored: shell in {h_s}, in your home folder: none was saved\n\
         w:1.0  restored: shell in {h_s}, in your home folder: none was saved\n\
         restored 2 of 2 panes, 0 already there or running, 0 failed, 2 in your home folder\n"
    );
    assert_eq!((out.status.code(), text(&out.stdout)), (Some(0), want), "{}", text(&out.stderr));
    fake::folders(&r.sock, "=w");
    let f = "#{window_index}.#{pane_index} #{pane_current_path}";
    assert_eq!(r.tmux(&["list-panes", "-s", "-t", "=w", "-F", f]), format!("0.0 {h_s}\n1.0 {h_s}"));
}

/// #2689: a second pane with no folder saved splits in your home folder, though the pane it
/// splits is in another, where tmux would start it: the restore names the folder to tmux.
#[test]
fn a_second_pane_with_no_folder_saved_splits_in_your_home_folder() {
    let Some(r) = Rig::start("homesplit") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let (a, c, h) = (r.dir.join("a"), r.dir.join("c"), r.dir.join("h"));
    std::fs::create_dir_all(&h).unwrap();
    let (a_s, h_s) = (a.display().to_string(), h.display().to_string());
    r.tmux(&["split-window", "-d", "-t", "alpha:0", "-c", &a_s, "sleep 300"]);
    fake::folders(&r.sock, "=alpha");
    let saved = r.layout(&["save"]);
    assert!(saved.status.success(), "{}", text(&saved.stderr));
    // that save, with one session in place of its sessions: alpha's window of two shell panes,
    // the first in a and the second with no folder
    let file = r.saves().remove(0);
    let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    let layout = v["sessions"][0]["windows"][0]["layout"].clone();
    let panes = json!([
        { "index": 0, "cwd": a_s, "role": "", "run": null },
        { "index": 1, "cwd": null, "role": "", "run": null }
    ]);
    let window = json!({ "index": 0, "name": "w0", "auto_name": true, "layout": layout, "panes": panes });
    v["sessions"] = json!([{ "name": "w", "windows": [window] }]);
    std::fs::write(&file, v.to_string()).unwrap();
    let out = restore_from(&r, &c, &h);
    let want = format!(
        "w:0.0  restored: shell in {a_s}\n\
         w:0.1  restored: shell in {h_s}, in your home folder: none was saved\n\
         restored 2 of 2 panes, 0 already there or running, 0 failed, 1 in your home folder\n"
    );
    assert_eq!((out.status.code(), text(&out.stdout)), (Some(0), want), "{}", text(&out.stderr));
    fake::folders(&r.sock, "=w");
    let f = "#{pane_index} #{pane_current_path}";
    assert_eq!(r.tmux(&["list-panes", "-t", "=w:0", "-F", f]), format!("0 {a_s}\n1 {h_s}"));
}

/// #1796: a save with a Claude pane and an ssh pane, restored on a server started from a folder
/// that was removed first, as `tm -r` run from such a folder starts one. tmux 3.8 then starts
/// each new pane in that removed folder, whatever its `-c` says. Each pane's command enters
/// its own folder before its program starts, so both start where they were saved: the stand-ins
/// write the folder they run in.
#[test]
fn panes_start_in_their_folders_on_a_server_started_in_a_removed_folder() {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::process::CommandExt;
    let Some(mut r) = Rig::start("removed") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let (a, c, s, acct) = (r.dir.join("a"), r.dir.join("c"), r.dir.join("s"), r.dir.join("acct"));
    let ts = transcript(&acct, &c);
    std::fs::create_dir_all(ts.parent().unwrap()).unwrap();
    std::fs::write(&ts, "").unwrap();
    let (c_s, s_s, acct_s) = (c.display().to_string(), s.display().to_string(), acct.display().to_string());
    let (claude, _) = r.pane(&["new-session", "-s", "w"], "claude", "c", &[]);
    for (opt, val) in [
        ("@panestate", "idle"),
        ("@cockpit_session", ID),
        ("@cockpit_cfg", &acct_s),
        ("@cockpit_resume_dir", &c_s),
    ] {
        r.tmux(&["set-option", "-p", "-t", &claude, opt, val]);
    }
    // the ssh stand-in: a copy of bash named ssh, so that tmux names the pane ssh, whose script
    // writes the folder it runs in. The save keeps its argv, and the restore runs that again
    let (ssh, ssh_ran) = (r.dir.join("ssh"), r.dir.join("ssh.ran"));
    fake::copy_exec(Path::new("/bin/bash"), &ssh);
    let ssh_s = ssh.display().to_string();
    let script = format!("readlink /proc/$$/cwd > \"{}\"; sleep 300; :", ssh_ran.display());
    let job = format!("exec {ssh_s} -c '{script}' u@h");
    let pane = r.tmux(&["new-window", "-d", "-P", "-F", "#{pane_id}", "-t", "w:", "-c", &s_s, &job]);
    fake::settle(&r.sock, &pane, "ssh", &[&ssh_s, "-c", &script, "u@h"]);
    let saved = r.layout(&["save"]);
    assert!(saved.status.success(), "{}", text(&saved.stderr));
    // what a stand-in wrote, once it has
    let ran = |f: &Path| {
        let mut said = String::new();
        for _ in 0..50 {
            said = std::fs::read_to_string(f).unwrap_or_default();
            if !said.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        said
    };
    assert_eq!(ran(&ssh_ran), format!("{s_s}\n"), "on a server started in a folder that is there");

    // the Claude stand-in, the restore's COCKPIT_CLAUDE, found on the restore's PATH: it writes the
    // folder it runs in, marks its pane with its session as the SessionStart hook does, then runs
    // on as a process named claude
    let (bin, real, claude_ran) = (r.dir.join("bin"), r.dir.join("real"), r.dir.join("claude.ran"));
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&real).unwrap();
    fake::copy_exec(Path::new("/bin/bash"), &real.join("claude"));
    fake::write_exec(
        &bin.join("claude-stub"),
        &format!(
            "#!/bin/sh\nreadlink /proc/$$/cwd > '{}'\nfor id; do :; done\n\
             tmux set-option -p -t \"$TMUX_PANE\" @cockpit_session \"$id\"\nexec '{}' -c 'sleep 300; :'\n",
            claude_ran.display(),
            real.join("claude").display()
        ),
    );
    // the server again, started in a folder removed before it runs, as probe-1796c's a1 started
    // one: the folder is entered, then removed in the child before tmux runs
    r.server.stop();
    std::fs::remove_file(&ssh_ran).unwrap();
    let gone = r.dir.join("gone");
    std::fs::create_dir(&gone).unwrap();
    let at = std::ffi::CString::new(gone.as_os_str().as_bytes()).unwrap();
    assert!(r.server.start(|cmd| {
        cmd.current_dir(&gone);
        // SAFETY: rmdir is async-signal-safe, and `at` was made before the fork.
        unsafe {
            cmd.pre_exec(move || match libc::rmdir(at.as_ptr()) {
                0 => Ok(()),
                _ => Err(std::io::Error::last_os_error()),
            })
        };
        cmd.args(["new-session", "-d", "-s", "keep", "-c"]).arg(&a).arg("sleep 300");
    }));
    let pid = r.tmux(&["display-message", "-p", "#{pid}"]);
    let cwd = std::fs::read_link(format!("/proc/{pid}/cwd")).unwrap();
    let deleted = format!("{} (deleted)", gone.display());
    assert_eq!(cwd, Path::new(&deleted), "the server runs in the removed folder");
    r.tmux(&["set-option", "-g", "@cockpit_agents_glob", "|claude|"]);
    let out = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["layout", "restore", "latest"])
        .env("COCKPIT_TMUX", format!("tmux -L {}", r.sock))
        .env("XDG_STATE_HOME", r.dir.join("state"))
        .env("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default()))
        .env_remove("TMUX")
        .env_remove("COCKPIT_READONLY")
        .env("COCKPIT_CLAUDE", "claude-stub")
        .output()
        .unwrap();
    let report = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{}{report}", text(&out.stderr));
    // each waited for until it ran: the Claude pane marked, and the ssh pane named ssh
    let claude_line = format!("w:0.0  restored: claude 0b5e7c1a ({acct_s}) in {c_s}\n");
    assert!(report.contains(&claude_line), "{report}");
    assert!(!report.contains(" did not start in "), "{report}");
    let counts = "restored 3 of 3 panes, 0 already there or running, 0 failed\n";
    assert!(report.ends_with(counts), "{report}");
    assert_eq!(ran(&claude_ran), format!("{c_s}\n"), "the Claude pane in its folder: {report}");
    assert_eq!(ran(&ssh_ran), format!("{s_s}\n"), "the ssh pane started in its folder: {report}");
}

/// A save of window `w:0`: a Claude pane started with `flags`, whose session [`ID`] of account
/// `acct` started in `c`, beside a shell in `a`.
fn save_claude_beside_a_shell(r: &Rig, flags: &[&str]) {
    let (a, c, acct) = (r.dir.join("a"), r.dir.join("c"), r.dir.join("acct"));
    let ts = transcript(&acct, &c);
    std::fs::create_dir_all(ts.parent().unwrap()).unwrap();
    std::fs::write(&ts, "").unwrap();
    let (a_s, c_s, acct_s) = (a.display().to_string(), c.display().to_string(), acct.display().to_string());
    let (claude, _) = r.pane(&["new-session", "-s", "w"], "claude", "c", flags);
    for (opt, val) in [
        ("@panestate", "idle"),
        ("@cockpit_session", ID),
        ("@cockpit_cfg", &acct_s),
        ("@cockpit_resume_dir", &c_s),
    ] {
        r.tmux(&["set-option", "-p", "-t", &claude, opt, val]);
    }
    r.tmux(&["split-window", "-d", "-t", "w:0", "-c", &a_s, "sleep 300"]);
    fake::folders(&r.sock, "=w");
    let saved = r.layout(&["save"]);
    assert!(saved.status.success(), "{}", text(&saved.stderr));
}

/// That save restored into a fresh server: the Claude pane fails with `why`, its line ending in
/// `flags`, the ones the save has. No Claude is started, and the shell beside it comes back.
fn the_claude_pane_fails_alone(r: &mut Rig, why: &str, flags: &str) {
    let a = r.dir.join("a");
    let (a_s, acct_s) = (a.display().to_string(), r.dir.join("acct").display().to_string());
    // a claude that would start: it says so, and marks its pane as the SessionStart hook does
    let (bin, ran) = (r.dir.join("bin"), r.dir.join("claude.ran"));
    std::fs::create_dir_all(&bin).unwrap();
    fake::write_exec(
        &bin.join("claude-stub"),
        &format!(
            "#!/bin/sh\n: > '{}'\nfor id; do :; done\n\
             tmux set-option -p -t \"$TMUX_PANE\" @cockpit_session \"$id\"\nexec sleep 300\n",
            ran.display()
        ),
    );
    r.server.stop();
    assert!(r.server.start(|c| {
        c.args(["new-session", "-d", "-s", "keep", "-c"]).arg(&a).arg("sleep 300");
    }));
    r.list_agents();
    let out = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["layout", "restore", "latest"])
        .env("COCKPIT_TMUX", format!("tmux -L {}", r.sock))
        .env("XDG_STATE_HOME", r.dir.join("state"))
        .env("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default()))
        .env_remove("TMUX")
        .env_remove("COCKPIT_READONLY")
        .env("COCKPIT_CLAUDE", "claude-stub")
        .output()
        .unwrap();
    let report = text(&out.stdout);
    let failed = format!("w:0.0  failed: {why} (claude 0b5e7c1a ({acct_s}){flags})\n");
    assert!(report.contains(&failed), "{}{report}", text(&out.stderr));
    assert!(report.contains(&format!("w:0.1  restored: shell in {a_s}\n")), "{report}");
    assert_eq!(out.status.code(), Some(3), "{report}");
    assert_eq!(text(&out.stderr), "", "no Claude was started");
    assert!(!ran.exists(), "no Claude was started");
    fake::folders(&r.sock, "=w");
    assert_eq!(r.tmux(&["list-panes", "-t", "=w:0", "-F", "#{pane_current_path}"]), a_s);
}

/// #1691: the folder of a saved Claude pane's `--add-dir` is gone before the restore. That pane
/// fails with the flag and the folder, and no Claude is started without it. The pane beside it
/// comes back.
#[test]
fn a_claude_pane_whose_flags_folder_is_gone_fails_alone() {
    let Some(mut r) = Rig::start("flaggone") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let lib = r.dir.join("lib");
    std::fs::create_dir(&lib).unwrap();
    let flag = format!("--add-dir {}", lib.display());
    save_claude_beside_a_shell(&r, &["--add-dir", &lib.display().to_string()]);
    std::fs::remove_dir(&lib).unwrap();
    the_claude_pane_fails_alone(&mut r, &format!("{flag}: no folder there"), &format!(" {flag}"));
}

/// #1691: a Claude pane was started with `--restricted`, which a restore does not pass again or
/// drop, beside a flag that it passes again. The save has none of its flags, and its reason names
/// that one. The pane fails with it, and no Claude is started without the flag. The pane beside
/// it comes back.
#[test]
fn a_claude_pane_started_with_a_flag_not_listed_fails_alone() {
    let Some(mut r) = Rig::start("notlisted") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let dir = r.dir.join("s").display().to_string();
    save_claude_beside_a_shell(&r, &["--add-dir", &dir, "--restricted"]);
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&r.saves()[0]).unwrap()).unwrap();
    let run = &v["sessions"][1]["windows"][0]["panes"][0]["run"]["claude"];
    let why = "a restore cannot pass --restricted again";
    let saved = (&run["args"], &run["args_fault"], &run["left_out"]);
    assert_eq!(saved, (&Value::Null, &json!(why), &json!([])), "{v}");
    the_claude_pane_fails_alone(&mut r, why, "");
}

/// #2003: agent-state unsets @panestate while a session lives on: at its start, after a turn that
/// was interrupted or an ask that ended unanswered, and at an idle prompt. The config dir the hooks
/// recorded for the session stays. A save of a Claude pane with no @panestate is the same as one
/// with it, and a restore resumes the session under that dir. The stand-in claude writes the
/// CLAUDE_CONFIG_DIR it runs under and its words.
#[test]
fn a_claude_pane_with_no_panestate_is_saved_and_resumed_under_its_account() {
    let Some(mut r) = Rig::start("nostate") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    save_claude_beside_a_shell(&r, &[]);
    let name = r.saves()[0].file_name().unwrap().to_string_lossy().into_owned();
    let (a, c, acct) = (r.dir.join("a"), r.dir.join("c"), r.dir.join("acct"));
    let (c_s, acct_s) = (c.display().to_string(), acct.display().to_string());
    r.tmux(&["set-option", "-p", "-u", "-t", "=w:0.0", "@panestate"]);
    let marks = "#{@panestate}|#{@cockpit_session}|#{@cockpit_cfg}";
    assert_eq!(r.tmux(&["display-message", "-p", "-t", "=w:0.0", marks]), format!("|{ID}|{acct_s}"));
    let again = r.layout(&["save"]);
    assert_eq!(text(&again.stdout), format!("same as {name}\n"), "{}", text(&again.stderr));
    assert_eq!(r.saves().len(), 1);
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&r.saves()[0]).unwrap()).unwrap();
    let run = &v["sessions"][1]["windows"][0]["panes"][0]["run"]["claude"];
    assert_eq!((&run["session"], &run["config"]), (&json!(ID), &json!(acct_s)), "{v}");

    // a fresh server, and a stand-in that marks its pane as the SessionStart hook does
    let (bin, ran) = (r.dir.join("bin"), r.dir.join("claude.ran"));
    std::fs::create_dir_all(&bin).unwrap();
    fake::write_exec(
        &bin.join("claude-stub"),
        &format!(
            "#!/bin/sh\nprintf '%s|%s\\n' \"$CLAUDE_CONFIG_DIR\" \"$*\" > '{}'\nfor id; do :; done\n\
             tmux set-option -p -t \"$TMUX_PANE\" @cockpit_session \"$id\"\nexec sleep 300\n",
            ran.display()
        ),
    );
    r.server.stop();
    assert!(r.server.start(|cmd| {
        cmd.args(["new-session", "-d", "-s", "keep", "-c"]).arg(&a).arg("sleep 300");
    }));
    r.list_agents();
    let out = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["layout", "restore", "latest"])
        .env("COCKPIT_TMUX", format!("tmux -L {}", r.sock))
        .env("XDG_STATE_HOME", r.dir.join("state"))
        .env("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default()))
        .env_remove("TMUX")
        .env_remove("COCKPIT_READONLY")
        .env("COCKPIT_CLAUDE", "claude-stub")
        .output()
        .unwrap();
    let report = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{}{report}", text(&out.stderr));
    let restored = format!("w:0.0  restored: claude 0b5e7c1a ({acct_s}) in {c_s}\n");
    assert!(report.contains(&restored), "{report}");
    assert_eq!(std::fs::read_to_string(&ran).unwrap(), format!("{acct_s}|--resume {ID}\n"));
}

/// #2859: a restore resumed a conversation, and its claude runs with `--resume <id>`, but no
/// SessionStart hook has marked its pane yet: the stand-in marks it, so the first restore sees it
/// start, and the mark is taken off after, as before the hook ran. A second restore finds the
/// window by that argv: it adds nothing, and the pane's line names the live pane the conversation
/// runs in. With that window gone, a third restore adds it again, as it did before.
#[test]
fn a_second_restore_finds_a_claude_its_hook_has_not_marked_by_its_resume_flag() {
    let Some(mut r) = Rig::start("unmarked") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    save_claude_beside_a_shell(&r, &[]);
    let (a, c, acct) = (r.dir.join("a"), r.dir.join("c"), r.dir.join("acct"));
    let (c_s, acct_s) = (c.display().to_string(), acct.display().to_string());
    // the stand-in marks its pane, then runs on as a process named claude whose argv holds the
    // words the restore gave it, `--resume <id>` last, and runs no hook
    let (bin, real) = (r.dir.join("bin"), r.dir.join("real"));
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&real).unwrap();
    fake::copy_exec(Path::new("/bin/bash"), &real.join("claude"));
    fake::write_exec(
        &bin.join("claude-stub"),
        &format!(
            "#!/bin/sh\nfor id; do :; done\ntmux set-option -p -t \"$TMUX_PANE\" @cockpit_session \"$id\"\n\
             exec '{}' -c 'sleep 300; :' claude \"$@\"\n",
            real.join("claude").display()
        ),
    );
    r.server.stop();
    assert!(r.server.start(|cmd| {
        cmd.args(["new-session", "-d", "-s", "keep", "-c"]).arg(&a).arg("sleep 300");
    }));
    r.list_agents();
    let restore = |r: &Rig| {
        Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
            .args(["layout", "restore", "latest"])
            .env("COCKPIT_TMUX", format!("tmux -L {}", r.sock))
            .env("XDG_STATE_HOME", r.dir.join("state"))
            .env("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default()))
            .env_remove("TMUX")
            .env_remove("COCKPIT_READONLY")
            .env("COCKPIT_CLAUDE", "claude-stub")
            .output()
            .unwrap()
    };
    let restored = format!("w:0.0  restored: claude 0b5e7c1a ({acct_s}) in {c_s}\n");
    let first = restore(&r);
    let report = text(&first.stdout);
    assert_eq!(first.status.code(), Some(0), "{}{report}", text(&first.stderr));
    assert!(report.contains(&restored), "{report}");
    let pane = |f: &str| r.tmux(&["display-message", "-p", "-t", "=w:0.0", f]);
    let mut runs = String::new();
    for _ in 0..50 {
        runs = pane("#{pane_current_command}");
        if runs == "claude" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert_eq!(runs, "claude");
    r.tmux(&["set-option", "-p", "-u", "-t", "=w:0.0", "@cockpit_session"]);
    assert_eq!(pane("#{@cockpit_session}"), "", "no session id, as before the hook ran");

    let again = restore(&r);
    let id = pane("#{pane_id}");
    assert_eq!(
        (again.status.code(), text(&again.stdout), text(&again.stderr)),
        (
            Some(0),
            format!(
                "alpha:0.0  already there\nw:0.0  already there, claude 0b5e7c1a runs in {id}\nw:0.1  already there\n\
                 restored 0 of 3 panes, 3 already there or running, 0 failed\n"
            ),
            String::new()
        )
    );
    assert_eq!(
        r.tmux(&["list-windows", "-t", "=w:", "-F", "#{window_index}"]),
        "0",
        "no window added"
    );

    // no window landed: the restore adds it, as it did before
    r.tmux(&["kill-session", "-t", "=w"]);
    let third = restore(&r);
    let report = text(&third.stdout);
    assert_eq!(third.status.code(), Some(0), "{}{report}", text(&third.stderr));
    assert!(report.contains(&restored), "{report}");
}

/// #2077, the owner's case: a Claude pane holds its session id with no `@cockpit_resume_dir`, as
/// one saved before that option (#1744), and `claude --resume <id>` there carries the same id. The
/// resume's SessionStart hook (`cockpit-tui hook session`, `source` `resume`) writes the folder
/// claude was started in, so a save keeps it, and a restore on a fresh server resumes the session
/// in that folder. A failure shows the restore's stdout and stderr.
#[test]
fn a_session_resumed_under_the_id_its_pane_held_is_saved_with_its_folder_and_comes_back() {
    let Some(mut r) = Rig::start("resumed") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let (a, c, acct) = (r.dir.join("a"), r.dir.join("c"), r.dir.join("acct"));
    let ts = transcript(&acct, &c);
    std::fs::create_dir_all(ts.parent().unwrap()).unwrap();
    std::fs::write(&ts, "").unwrap();
    let (c_s, acct_s) = (c.display().to_string(), acct.display().to_string());
    let (claude, _) = r.pane(&["new-session", "-s", "w"], "claude", "c", &[]);
    for (opt, val) in [("@panestate", "idle"), ("@cockpit_session", ID), ("@cockpit_cfg", &acct_s)] {
        r.tmux(&["set-option", "-p", "-t", &claude, opt, val]);
    }
    // the resume's SessionStart, as Claude Code hands it to the hook's thin entry
    let pay = format!(
        r#"{{"session_id":"{ID}","transcript_path":"{}","cwd":"{c_s}","hook_event_name":"SessionStart","source":"resume"}}"#,
        ts.display()
    );
    let mut hook = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["hook", "--abi", &ABI.to_string(), "session"])
        .env("COCKPIT_TMUX", format!("tmux -L {}", r.sock))
        .env("TMUX_PANE", &claude)
        // a pane's TMUX, which the verb needs to write (#2069): COCKPIT_TMUX's -L picks the server
        .env("TMUX", "/zz/default,1,0")
        // the resumed claude's own config dir, which a SessionStart's off records with the pane's
        // own part (#194, #2112), as the hook of a claude on that account sees it
        .env("CLAUDE_CONFIG_DIR", &acct_s)
        // the cockpit-msg a resume's start note names, and a state folder of the rig's for the mail
        // it counts (#2672)
        .env("COCKPIT_MSG", env!("CARGO_BIN_EXE_cockpit-tui"))
        .env("XDG_STATE_HOME", r.dir.join("state"))
        .env_remove("CLAUDE_CODE_SUBPROCESS_ENV_SCRUB")
        .env_remove("COCKPIT_READONLY")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    hook.stdin.take().unwrap().write_all(format!("{pay}\n").as_bytes()).unwrap();
    let hooked = hook.wait_with_output().unwrap();
    assert_eq!(hooked.status.code(), Some(0), "{}", text(&hooked.stderr));
    let saved = r.layout(&["save"]);
    assert!(saved.status.success(), "{}", text(&saved.stderr));

    // a fresh server, and a stand-in that marks its pane as the SessionStart hook does
    let (bin, ran) = (r.dir.join("bin"), r.dir.join("claude.ran"));
    std::fs::create_dir_all(&bin).unwrap();
    fake::write_exec(
        &bin.join("claude-stub"),
        &format!(
            "#!/bin/sh\nprintf '%s|%s\\n' \"$CLAUDE_CONFIG_DIR\" \"$*\" > '{}'\nfor id; do :; done\n\
             tmux set-option -p -t \"$TMUX_PANE\" @cockpit_session \"$id\"\nexec sleep 300\n",
            ran.display()
        ),
    );
    r.server.stop();
    assert!(r.server.start(|cmd| {
        cmd.args(["new-session", "-d", "-s", "keep", "-c"]).arg(&a).arg("sleep 300");
    }));
    r.list_agents();
    let out = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["layout", "restore", "latest"])
        .env("COCKPIT_TMUX", format!("tmux -L {}", r.sock))
        .env("XDG_STATE_HOME", r.dir.join("state"))
        .env("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default()))
        .env_remove("TMUX")
        .env_remove("COCKPIT_READONLY")
        .env("COCKPIT_CLAUDE", "claude-stub")
        .output()
        .unwrap();
    let (report, err) = (text(&out.stdout), text(&out.stderr));
    let restored = format!("w:0.0  restored: claude 0b5e7c1a ({acct_s}) in {c_s}\n");
    assert!(
        out.status.code() == Some(0) && report.contains(&restored),
        "exit {:?}\nthe restore's stdout:\n{report}the restore's stderr:\n{err}",
        out.status.code()
    );
    assert_eq!(std::fs::read_to_string(&ran).unwrap(), format!("{acct_s}|--resume {ID}\n"));
}

/// #2008: a Claude pane started with JSON typed as a value of `--mcp-config`, between two of its
/// files, and of `--settings`. Each JSON holds `'`, `"`, `$`, a backtick, `\` and characters
/// that are not ASCII. The save keeps each value as typed, in its place, and a restore on a fresh
/// server passes the saved words again, byte for byte. No output shows the JSON: not the save's line,
/// notes or reason, the plan's or the restore's lines, the report the picker shows, stderr or the
/// log `COCKPIT_LOG` names. tmux keeps each command it runs for `show-messages`, so the JSON is
/// there only on the restore's own command that starts the pane.
#[test]
fn a_json_value_comes_back_as_typed_and_no_output_shows_it() {
    const MARK: &str = "zz2008marker";
    let Some(mut r) = Rig::start("json") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let (a, c, acct) = (r.dir.join("a"), r.dir.join("c"), r.dir.join("acct"));
    let ts = transcript(&acct, &c);
    std::fs::create_dir_all(ts.parent().unwrap()).unwrap();
    std::fs::write(&ts, "").unwrap();
    let (c_s, acct_s) = (c.display().to_string(), acct.display().to_string());
    let [m, n] = ["m.json", "n.json"].map(|f| r.dir.join(f).display().to_string());
    for f in [&m, &n] {
        std::fs::write(f, "{}").unwrap();
    }
    let mcp = r#"{"mcpServers":{"zz2008marker":{"command":"/bin/true","args":["it's \"$HOME\" `id` \\ é ☃"]}}}"#;
    let settings = r#"{"env":{"ZZ":"zz2008marker $PATH 'q' \"d\" `x` \\ ü"}}"#;
    // the live pane runs these words as they are: tmux execs a command of several words with no
    // shell. A copy of bash named claude, so the save reads it as Claude Code
    let live = r.dir.join("claude");
    fake::copy_exec(Path::new("/bin/bash"), &live);
    let mut argv = fake::started(&live);
    argv.extend(["--mcp-config", m.as_str(), mcp, n.as_str(), "--settings", settings].map(String::from));
    let mut new = vec!["new-session", "-d", "-s", "w", "-P", "-F", "#{pane_id}", "-c", c_s.as_str()];
    new.extend(argv.iter().map(String::as_str));
    let pane = r.tmux(&new);
    fake::settle(&r.sock, &pane, "claude", &argv.iter().map(String::as_str).collect::<Vec<_>>());
    for (opt, val) in [("@cockpit_session", ID), ("@cockpit_cfg", &acct_s), ("@cockpit_resume_dir", &c_s)] {
        r.tmux(&["set-option", "-p", "-t", &pane, opt, val]);
    }
    // the restore's stand-in claude writes its words, each ended by a NUL, and marks its pane as
    // the SessionStart hook does
    let (bin, real, ran) = (r.dir.join("bin"), r.dir.join("real"), r.dir.join("claude.ran"));
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&real).unwrap();
    fake::copy_exec(Path::new("/bin/bash"), &real.join("claude"));
    fake::write_exec(
        &bin.join("claude-stub"),
        &format!(
            "#!/bin/sh\nprintf '%s\\0' \"$@\" > '{}'\nfor id; do :; done\n\
             tmux set-option -p -t \"$TMUX_PANE\" @cockpit_session \"$id\"\nexec '{}' -c 'sleep 300; :'\n",
            ran.display(),
            real.join("claude").display()
        ),
    );
    let (log, path) = (
        r.dir.join("cockpit.log"),
        format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default()),
    );
    let layout = |r: &Rig, args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
            .arg("layout")
            .args(args)
            .env("COCKPIT_TMUX", format!("tmux -L {}", r.sock))
            .env("XDG_STATE_HOME", r.dir.join("state"))
            .env("COCKPIT_LOG", &log)
            .env("PATH", &path)
            .env("COCKPIT_CLAUDE", "claude-stub")
            .env_remove("TMUX")
            .env_remove("COCKPIT_READONLY")
            .output()
            .unwrap()
    };
    let saved = layout(&r, &["save"]);
    assert!(saved.status.success(), "{}", text(&saved.stderr));
    let body = std::fs::read_to_string(&r.saves()[0]).unwrap();
    let mut v: Value = serde_json::from_str(&body).unwrap();
    let args = ["--mcp-config", &m, "--mcp-config", mcp, "--mcp-config", &n, "--settings", settings];
    let run = &mut v["sessions"][1]["windows"][0]["panes"][0]["run"]["claude"];
    let kept = (&run["args"], &run["args_fault"], &run["left_out"]);
    assert_eq!(kept, (&json!(args), &Value::Null, &json!([])), "{body}");
    // the JSON is in the save's args alone
    run["args"] = Value::Null;
    assert!(!v.to_string().contains(MARK), "{body}");

    r.server.stop();
    assert!(r.server.start(|cmd| {
        cmd.args(["new-session", "-d", "-s", "keep", "-c"]).arg(&a).arg("sleep 300");
    }));
    r.tmux(&["set-option", "-g", "@cockpit_agents_glob", "|claude|"]);
    let plan = layout(&r, &["plan", "latest"]);
    assert_eq!(plan.status.code(), Some(0), "{}", text(&plan.stderr));
    let restored = layout(&r, &["restore", "latest"]);
    assert_eq!(
        restored.status.code(),
        Some(0),
        "{}{}",
        text(&restored.stderr),
        text(&restored.stdout)
    );
    let words = format!("--mcp-config {m} --mcp-config {{...}} --mcp-config {n} --settings {{...}}");
    let line = |done: &str| format!("w:0.0  {done}: claude 0b5e7c1a ({acct_s}) {words} in {c_s}\n");
    assert!(text(&plan.stdout).contains(&line("restore")), "{}", text(&plan.stdout));
    assert!(text(&restored.stdout).contains(&line("restored")), "{}", text(&restored.stdout));
    let kept = std::fs::read_to_string(r.dir.join("state/tmux-cockpit/layouts/last-restore.txt")).unwrap();
    assert!(kept.contains(&line("restored")), "{kept}");
    let mut said = Vec::new();
    for _ in 0..50 {
        said = std::fs::read(&ran).unwrap_or_default();
        if !said.is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let mut want = Vec::new();
    for word in args.iter().chain(&["--resume", ID]) {
        want.extend_from_slice(word.as_bytes());
        want.push(0);
    }
    assert_eq!(said, want, "the stand-in's words, byte for byte");
    let logged = std::fs::read_to_string(&log).unwrap_or_default();
    for (what, out) in [
        ("the save", text(&saved.stdout) + &text(&saved.stderr)),
        ("the plan", text(&plan.stdout) + &text(&plan.stderr)),
        ("the restore", text(&restored.stdout) + &text(&restored.stderr)),
        ("last-restore.txt", kept),
        ("COCKPIT_LOG", logged),
    ] {
        assert!(!out.contains(MARK), "{what}: {out}");
    }
    // tmux keeps each command it runs, and the restore's that starts the pane holds the JSON
    let spawn = [" command: new-session ", " command: new-window ", " command: split-window "];
    for l in r.tmux(&["show-messages"]).lines().filter(|l| l.contains(MARK)) {
        assert!(spawn.iter().any(|s| l.contains(s)), "{l}");
    }
}

/// #2008: tmux's client refuses a command whose words pass 16 KB with "command too long", and a
/// restore passes a saved JSON value in the command that starts its pane. The save is edited by
/// hand, as no live pane can be started with such a JSON through tmux either. In window w:0 a
/// plain Claude pane comes first, then one whose JSON passes the limit: that one fails alone with
/// tmux's words, and the first comes back. In window w:1 such a pane comes first: tmux makes no
/// window, so the shell after it fails with the same words. Window w:2 comes back.
#[test]
fn a_command_past_tmuxs_limit_fails_its_pane_with_tmuxs_words() {
    const ID2: &str = "1c2d3e4f-0000-4000-8000-000000000002";
    const ID3: &str = "2d3e4f50-0000-4000-8000-000000000003";
    let Some(mut r) = Rig::start("toolong") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let (a, c, acct) = (r.dir.join("a"), r.dir.join("c"), r.dir.join("acct"));
    let ts = transcript(&acct, &c);
    std::fs::create_dir_all(ts.parent().unwrap()).unwrap();
    for id in [ID, ID2, ID3] {
        std::fs::write(ts.with_file_name(format!("{id}.jsonl")), "").unwrap();
    }
    let saved = r.layout(&["save"]);
    assert!(saved.status.success(), "{}", text(&saved.stderr));
    // that save, with session w in place of its sessions
    let file = r.saves().remove(0);
    let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    let layout = v["sessions"][0]["windows"][0]["layout"].clone();
    let big = format!(r#"{{"mcpServers":{{"big":{{"command":"{}"}}}}}}"#, "x".repeat(17 << 10));
    let claude = |id: &str, args: Value| {
        json!({ "claude": { "session": id, "config": acct, "dir": c,
                            "args": args, "args_fault": null, "left_out": [] } })
    };
    let window = |index: u32, runs: Vec<Value>| {
        let panes: Vec<Value> = runs
            .into_iter()
            .enumerate()
            .map(|(i, run)| json!({ "index": i, "cwd": a, "role": "", "run": run }))
            .collect();
        json!({ "index": index, "name": format!("w{index}"), "auto_name": false, "layout": layout, "panes": panes })
    };
    let wide = || json!(["--mcp-config", big]);
    let windows = [
        window(0, vec![claude(ID, json!([])), claude(ID2, wide())]),
        window(1, vec![claude(ID3, wide()), Value::Null]),
        window(2, vec![Value::Null]),
    ];
    v["sessions"] = json!([{ "name": "w", "windows": windows }]);
    std::fs::write(&file, v.to_string()).unwrap();

    // a stand-in claude that marks its pane as the SessionStart hook does
    let bin = r.dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    fake::write_exec(
        &bin.join("claude-stub"),
        "#!/bin/sh\nfor id; do :; done\ntmux set-option -p -t \"$TMUX_PANE\" @cockpit_session \"$id\"\nexec sleep 300\n",
    );
    r.server.stop();
    assert!(r.server.start(|cmd| {
        cmd.args(["new-session", "-d", "-s", "keep", "-c"]).arg(&a).arg("sleep 300");
    }));
    r.list_agents();
    let out = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["layout", "restore", "latest"])
        .env("COCKPIT_TMUX", format!("tmux -L {}", r.sock))
        .env("XDG_STATE_HOME", r.dir.join("state"))
        .env("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default()))
        .env_remove("TMUX")
        .env_remove("COCKPIT_READONLY")
        .env("COCKPIT_CLAUDE", "claude-stub")
        .output()
        .unwrap();
    let report = text(&out.stdout);
    assert_eq!(out.status.code(), Some(3), "{}{report}", text(&out.stderr));
    let (a_s, c_s, acct_s) = (a.display().to_string(), c.display().to_string(), acct.display().to_string());
    let too_long = |id8: &str| format!("failed: tmux: command too long (claude {id8} ({acct_s}) --mcp-config {{...}})");
    for line in [
        format!("w:0.0  restored: claude 0b5e7c1a ({acct_s}) in {c_s}\n"),
        format!("w:0.1  {}\n", too_long("1c2d3e4f")),
        format!("w:1.0  {}\n", too_long("2d3e4f50")),
        "w:1.1  failed: tmux: command too long (shell)\n".to_string(),
        format!("w:2.0  restored: shell in {a_s}\n"),
        "w:1    failed: no pane restored\n".to_string(),
        "restored 2 of 5 panes, 0 already there or running, 3 failed\n".to_string(),
    ] {
        assert!(report.contains(&line), "{line}{report}");
    }
}

/// #1797: a `-` alone after a value of a flag that takes many words is one more value, as Claude
/// Code reads it, so a deny rule after it is never lost. Between two values and as the last,
/// the save keeps none of the pane's flags and has the reason. #1973: `--tools` takes each word
/// up to the next flag, as Claude Code reads it, and a `--tools=value` no other word. A word that
/// reads as no tool name or rule, such as a prompt, fails the pane. #1980: the save writes each
/// flag that takes many words again before each value after the first, as typed, also after a
/// prompt typed first. #2008: JSON typed as a value is one of those values.
#[test]
fn a_dash_alone_among_a_flags_values_fails_the_pane_and_tools_takes_several_words() {
    let Some(r) = Rig::start("dash") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let (s, c) = (r.dir.join("s").display().to_string(), r.dir.join("c").display().to_string());
    let deny = json!("a value of --disallowedTools is no tool name or rule");
    let later = json!("a later value of --add-dir: not an absolute path");
    let tool = json!("a value of --tools is no tool name or rule");
    let [m, n] = ["m.json", "n.json"].map(|f| r.dir.join(f).display().to_string());
    for f in [&m, &n] {
        std::fs::write(f, "{}").unwrap();
    }
    // the flags, then the args and the reason the save has
    let rows: [(&[&str], Value, Value); 16] = [
        (&["--disallowedTools", "Edit", "-", "Bash"], Value::Null, deny.clone()),
        (&["--disallowedTools", "Edit", "-"], Value::Null, deny),
        (&["--add-dir", s.as_str(), "-", c.as_str()], Value::Null, later.clone()),
        (&["--add-dir", s.as_str(), "-"], Value::Null, later),
        (
            &["--tools", "Edit", "Bash"],
            json!(["--tools", "Edit", "--tools", "Bash"]),
            Value::Null,
        ),
        (&["--tools", "Edit,Bash"], json!(["--tools", "Edit,Bash"]), Value::Null),
        (
            &["--tools", "Edit,Read", "Bash", "-c"],
            json!(["--tools", "Edit,Read", "--tools", "Bash"]),
            Value::Null,
        ),
        (&["--tools=Edit,Bash"], json!(["--tools=Edit,Bash"]), Value::Null),
        (&["--tools=Edit", "Bash"], json!(["--tools=Edit"]), Value::Null),
        (&["--tools", "Edit", "continue"], Value::Null, tool),
        (
            &["--tools", "Edit", "Continue"],
            json!(["--tools", "Edit", "--tools", "Continue"]),
            Value::Null,
        ),
        (&["--tools", "Edit", "--", "Bash"], json!(["--tools", "Edit"]), Value::Null),
        (
            &["--allowed-tools", "Edit", "Bash"],
            json!(["--allowed-tools", "Edit", "--allowed-tools", "Bash"]),
            Value::Null,
        ),
        (
            &["--add-dir", s.as_str(), c.as_str()],
            json!(["--add-dir", s, "--add-dir", c]),
            Value::Null,
        ),
        (
            &["--mcp-config", "{}", m.as_str(), n.as_str()],
            json!(["--mcp-config", "{}", "--mcp-config", m, "--mcp-config", n]),
            Value::Null,
        ),
        (
            &["go", "--tools", "Edit", "Foo-bar", "Baz-qux"],
            json!(["--tools", "Edit", "--tools", "Foo-bar", "--tools", "Baz-qux"]),
            Value::Null,
        ),
    ];
    for (flags, _, _) in &rows {
        r.pane(&["new-window", "-t", "alpha:"], "claude", "c", flags);
    }
    let out = r.layout(&["save"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&r.saves()[0]).unwrap()).unwrap();
    for (i, (flags, args, fault)) in rows.iter().enumerate() {
        let run = &v["sessions"][0]["windows"][i + 1]["panes"][0]["run"]["claude"];
        assert_eq!((&run["args"], &run["args_fault"]), (args, fault), "{flags:?}: {v}");
    }
}

/// On a real tmux a closed pane answers `display-message` with an empty line and exit 0, not an
/// error. A Claude that ends at once fails its pane alone, with no 30 s wait, and its window,
/// closed with that first pane, comes back from the next one. Its session may close before the
/// listing after its new-session or after it: the next row makes the first sure.
#[test]
fn a_claude_that_ends_at_once_fails_alone_on_a_real_tmux() {
    claude_ends_at_once("ended", false);
}

/// #2746: a session closed with its first pane before the listing after its new-session, which
/// tmux then refuses: a stand-in tmux returns from that new-session only once the session is
/// gone. The pane fails as one that ended, and the next pane makes the window again.
#[test]
fn a_claude_whose_session_closed_before_its_listing_fails_alone_on_a_real_tmux() {
    claude_ends_at_once("endedgone", true);
}

/// The restore of a save of session `w` whose first pane runs a Claude that ends at once,
/// through a stand-in tmux that holds the first new-session until its session is gone when
/// `gone`.
fn claude_ends_at_once(name: &str, gone: bool) {
    let Some(mut r) = Rig::start(name) else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let (a, c, acct) = (r.dir.join("a"), r.dir.join("c"), r.dir.join("acct"));
    let ts = transcript(&acct, &c);
    std::fs::create_dir_all(ts.parent().unwrap()).unwrap();
    std::fs::write(&ts, "").unwrap();
    let (claude, _) = r.pane(&["new-session", "-s", "w"], "claude", "c", &[]);
    let (c_s, acct_s) = (c.display().to_string(), acct.display().to_string());
    for (opt, val) in [
        ("@panestate", "idle"),
        ("@cockpit_session", ID),
        ("@cockpit_cfg", &acct_s),
        ("@cockpit_resume_dir", &c_s),
    ] {
        r.tmux(&["set-option", "-p", "-t", &claude, opt, val]);
    }
    let a_s = a.display().to_string();
    r.tmux(&["split-window", "-d", "-t", "w:0", "-c", &a_s, "sleep 300"]);
    fake::folders(&r.sock, "=w");
    let saved = r.layout(&["save"]);
    assert!(saved.status.success(), "{}", text(&saved.stderr));

    // a claude that ends before any SessionStart, as a resume that fails does
    let bin = r.dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    fake::write_exec(&bin.join("claude-stub"), "#!/bin/sh\nexit 1\n");
    r.server.stop();
    assert!(r.server.start(|c| {
        c.args(["new-session", "-d", "-s", "keep", "-c"]).arg(&a).arg("sleep 300");
    }));
    r.list_agents();
    let (d, s) = (r.dir.display(), &r.sock);
    let stub = r.dir.join("gone-tmux");
    fake::stub_tmux(
        &stub,
        &format!(
            "if [ \"$1\" = new-session ] && [ ! -e '{d}/held' ]; then\n\
             : > '{d}/held'\n\
             tmux -L '{s}' \"$@\" || exit\n\
             i=0\n\
             while [ \"$i\" -lt 200 ] && tmux -L '{s}' has-session -t =w 2>/dev/null; do sleep 0.05; i=$((i + 1)); done\n\
             exit 0\n\
             fi\n\
             exec tmux -L '{s}' \"$@\"\n"
        ),
    );
    let tmux = if gone {
        stub.display().to_string()
    } else {
        format!("tmux -L {}", r.sock)
    };
    let started = std::time::Instant::now();
    let out = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["layout", "restore", "latest"])
        .env("COCKPIT_TMUX", tmux)
        .env("XDG_STATE_HOME", r.dir.join("state"))
        .env("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default()))
        .env_remove("TMUX")
        .env_remove("COCKPIT_READONLY")
        .env("COCKPIT_CLAUDE", "claude-stub")
        .output()
        .unwrap();
    let report = text(&out.stdout);
    assert!(started.elapsed() < std::time::Duration::from_secs(10), "no 30 s wait: {report}");
    assert_eq!(out.status.code(), Some(3), "{}{report}", text(&out.stderr));
    let ended = format!("w:0.0  failed: claude 0b5e7c1a ended before it started: its pane closed (claude 0b5e7c1a ({acct_s}))\n");
    assert!(report.contains(&ended), "{report}");
    assert!(report.contains(&format!("w:0.1  restored: shell in {a_s}\n")), "{report}");
    fake::folders(&r.sock, "=w");
    assert_eq!(
        r.tmux(&["list-panes", "-t", "=w:0", "-F", "#{pane_current_path}"]),
        a_s,
        "the window came back from its shell pane"
    );
}

/// #2746, #1957: on a real tmux whose server `exit-empty off` keeps up with no session, tmux
/// refuses `list-panes -a` with "no current target". The restore makes its first pane with
/// new-session, which needs no listing before it: every saved pane is made, and none fails.
#[test]
fn a_restore_on_a_server_with_no_session_makes_every_pane_on_a_real_tmux() {
    let Some(mut r) = Rig::start("nosession") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let a_s = r.dir.join("a").display().to_string();
    r.tmux(&["split-window", "-d", "-t", "alpha:0", "-c", &a_s, "sleep 300"]);
    fake::folders(&r.sock, "=alpha");
    let saved = r.layout(&["save"]);
    assert!(saved.status.success(), "{}", text(&saved.stderr));
    r.server.stop();
    assert!(r.server.start(|c| {
        c.args(["new-session", "-d", "-s", "keep", "-c"]).arg(&a_s).arg("sleep 300");
    }));
    r.tmux(&["set-option", "-g", "exit-empty", "off"]);
    r.tmux(&["kill-session", "-t", "=keep"]);
    assert_eq!(r.tmux(&["list-sessions", "-F", "#{session_id}"]), "", "a server with no session");
    r.list_agents();
    let out = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["layout", "restore", "latest"])
        .env("COCKPIT_TMUX", format!("tmux -L {}", r.sock))
        .env("XDG_STATE_HOME", r.dir.join("state"))
        .env_remove("TMUX")
        .env_remove("COCKPIT_READONLY")
        .output()
        .unwrap();
    let report = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{}{report}", text(&out.stderr));
    for k in 0..2 {
        assert!(report.contains(&format!("alpha:0.{k}  restored: shell in {a_s}\n")), "{report}");
    }
    assert!(
        report.ends_with("restored 2 of 2 panes, 0 already there or running, 0 failed\n"),
        "{report}"
    );
    assert_eq!(
        r.tmux(&["list-panes", "-t", "=alpha:0", "-F", "#{pane_id}"]).lines().count(),
        2,
        "{report}"
    );
}

/// #2746: in a session group every session shows each window of the group, so `list-panes -a`
/// lists a window the restore adds to one of them once per session. The restore lists only the
/// session it writes to, where each pane is listed once: a window of two panes added to a session
/// of a group comes back whole.
#[test]
fn a_window_restored_into_a_grouped_session_makes_every_pane_on_a_real_tmux() {
    let Some(r) = Rig::start("grouped") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let a_s = r.dir.join("a").display().to_string();
    r.tmux(&["new-window", "-d", "-t", "=alpha:1", "-c", &a_s, "sleep 300"]);
    r.tmux(&["split-window", "-d", "-t", "=alpha:1", "-c", &a_s, "sleep 300"]);
    fake::folders(&r.sock, "=alpha");
    let saved = r.layout(&["save"]);
    assert!(saved.status.success(), "{}", text(&saved.stderr));
    r.tmux(&["kill-window", "-t", "=alpha:1"]);
    r.tmux(&["new-session", "-d", "-t", "=alpha", "-s", "beta"]);
    assert_eq!(r.tmux(&["list-sessions", "-F", "#{session_group}"]), "alpha\nalpha", "a group");
    let out = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["layout", "restore", "latest"])
        .env("COCKPIT_TMUX", format!("tmux -L {}", r.sock))
        .env("XDG_STATE_HOME", r.dir.join("state"))
        .env_remove("TMUX")
        .env_remove("COCKPIT_READONLY")
        .output()
        .unwrap();
    let report = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{}{report}", text(&out.stderr));
    for k in 0..2 {
        assert!(report.contains(&format!("alpha:1.{k}  restored: shell in {a_s}\n")), "{report}");
    }
    assert!(report.ends_with(" 0 failed\n"), "{report}");
    assert_eq!(
        r.tmux(&["list-panes", "-t", "=alpha:1", "-F", "#{pane_id}"]).lines().count(),
        2,
        "{report}"
    );
}

/// awk's edit of a pane listing as tmux's format time limit cuts it: its first row stops after its
/// second field, so its end, a `\037` and the server's pid, is gone.
const CUT: &str = r#"NR == 1 { split($0, f, "\037"); printf "%s\037%s\037\n", f[1], f[2]; next } { print }"#;

/// #2718: `layout` through a stand-in tmux that hands every call to the rig's server, but passes
/// each of its first `edits` pane listings through the awk program `awk`. Its exit, stdout, stderr
/// and how many listings it made.
fn listed_layout(r: &Rig, edits: u32, awk: &str, args: &[&str], log: Option<&Path>) -> (Option<i32>, String, String, usize) {
    let stub = r.dir.join("cut-tmux");
    let d = r.dir.display();
    let s = &r.sock;
    fake::stub_tmux(
        &stub,
        &format!(
            "case \"$1\" in\n\
             list-panes) n=$(($(cat '{d}/n' 2>/dev/null || echo 0) + 1)); echo \"$n\" > '{d}/n'\n\
             if [ \"$n\" -le {edits} ]; then\n\
             tmux -L '{s}' \"$@\" | awk '{awk}'\n\
             exit 0\n\
             fi ;;\n\
             esac\n\
             exec tmux -L '{s}' \"$@\"\n"
        ),
    );
    let mut c = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"));
    c.arg("layout")
        .args(args)
        .env("COCKPIT_TMUX", &stub)
        .env("XDG_STATE_HOME", r.dir.join("state"))
        .env_remove("TMUX");
    match log {
        Some(l) => c.env("COCKPIT_LOG", l),
        None => c.env_remove("COCKPIT_LOG"),
    };
    let out = c.output().unwrap();
    let n = std::fs::read_to_string(r.dir.join("n")).unwrap_or_default();
    (
        out.status.code(),
        text(&out.stdout),
        text(&out.stderr),
        n.trim().parse().unwrap_or(0),
    )
}

/// The panes of `save`'s first window.
fn first_window_panes(save: &Path) -> usize {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(save).unwrap()).unwrap();
    v["sessions"][0]["windows"][0]["panes"].as_array().map_or(0, Vec::len)
}

/// #2718: a save whose pane listing tmux's time limit cut lists again, and the save holds every
/// pane. Before, the cut row was left out, and the save held one pane fewer.
#[test]
fn a_save_whose_pane_listing_was_cut_once_lists_again_and_saves_every_pane() {
    let Some(r) = Rig::start("cutonce") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let a = r.dir.join("a").display().to_string();
    r.tmux(&["split-window", "-d", "-t", "alpha:0", "-c", &a, "sleep 300"]);
    fake::folders(&r.sock, "=alpha");
    let (code, _, err, listings) = listed_layout(&r, 1, CUT, &["save"], None);
    let saves = r.saves();
    let panes = saves.first().map_or(0, |s| first_window_panes(s));
    assert_eq!((code, listings, saves.len(), panes), (Some(0), 2, 1, 2), "{err}");
}

/// #2718: a save whose listing was cut at each of its three reads writes no save, says so, and
/// records `cut:`, which the timer tries again a minute later.
#[test]
fn a_save_whose_pane_listing_was_cut_at_each_read_writes_none_and_records_a_cut() {
    let Some(r) = Rig::start("cutthrice") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let (code, _, err, listings) = listed_layout(&r, 3, CUT, &["save"], None);
    let why = "tmux cut the pane listing three times; no save written";
    let last = r.tmux(&["show-option", "-gqv", "@cockpit_layout_last"]);
    assert_eq!(
        (
            code,
            err,
            listings,
            r.saves().len(),
            last.split_once('\t').map(|(_, kept)| kept.to_string())
        ),
        (
            Some(1),
            format!("cockpit-tui: layout: {why}\n"),
            3,
            0,
            Some(format!("manual\tcut: {why}"))
        )
    );
}

/// #2718: an automatic save cut at each read prints nothing, as run-shell -b would show a client
/// what it prints, writes one line in the log, and records `cut:`. Before that line the log holds
/// the listing's three cut lines, each with the listing's label (#2699).
#[test]
fn an_automatic_save_cut_at_each_read_says_nothing_logs_one_line_and_records_a_cut() {
    let Some(r) = Rig::start("cutauto") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    // decided, so the automatic save does not skip before it reads the panes
    r.tmux(&["set-option", "-g", "@cockpit_restore_decided", "1"]);
    let log = r.dir.join("tui.log");
    let (code, out, err, _) = listed_layout(&r, 3, CUT, &["save", "--auto", "event"], Some(&log));
    let why = "tmux cut the pane listing three times; no save written";
    let logged = std::fs::read_to_string(&log).unwrap_or_default();
    let lines = logged
        .lines()
        .filter(|l| l.contains(&format!("layout save --auto event: {why}")))
        .count();
    let cuts: Vec<&str> = logged
        .lines()
        .filter_map(|l| l.split_once(' ').map(|(_, t)| t))
        .filter(|t| t.starts_with("tmux cut "))
        .collect();
    let last = r.tmux(&["show-option", "-gqv", "@cockpit_layout_last"]);
    assert_eq!(
        (
            code,
            out,
            err,
            r.saves().len(),
            last.split_once('\t').map(|(_, kept)| kept.to_string()),
            lines,
            cuts
        ),
        (
            Some(0),
            String::new(),
            String::new(),
            0,
            Some(format!("event\tcut: {why}")),
            1,
            vec![
                "tmux cut layout listing -, try 1 of 3",
                "tmux cut layout listing -, try 2 of 3",
                "tmux cut the layout listing - three times"
            ]
        ),
        "{logged}"
    );
}

/// #2718: a plan whose live listing was cut at each of its three reads is refused, and says so.
/// Before, the cut row was left out, and the plan said only that rows were.
#[test]
fn a_plan_whose_pane_listing_was_cut_at_each_read_is_refused_and_says_so() {
    let Some(r) = Rig::start("cutplan") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let first = r.layout(&["save"]);
    assert!(first.status.success(), "{}", text(&first.stderr));
    let (code, _, err, listings) = listed_layout(&r, 3, CUT, &["plan", "latest"], None);
    let why = "the live read: tmux cut the pane listing three times";
    assert_eq!((code, err, listings), (Some(1), format!("cockpit-tui: layout: {why}\n"), 3));
}

/// #2718: a pane the listing's popup test marks as cockpit's own popup, its first field 0, is not
/// saved. The test is a field of the row, not a `-f` filter, which tmux's time limit can cut and
/// so drop a pane's row whole.
#[test]
fn a_pane_the_listing_marks_as_a_popup_is_not_saved() {
    let Some(r) = Rig::start("popup") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let a = r.dir.join("a").display().to_string();
    r.tmux(&["split-window", "-d", "-t", "alpha:0", "-c", &a, "sleep 300"]);
    fake::folders(&r.sock, "=alpha");
    let popup = r#"NR == 1 { sub("^1\037", "0\037") } { print }"#;
    let (code, _, err, _) = listed_layout(&r, 9, popup, &["save"], None);
    let saves = r.saves();
    let panes = saves.first().map_or(0, |s| first_window_panes(s));
    assert_eq!((code, saves.len(), panes), (Some(0), 1, 1), "{err}");
}
