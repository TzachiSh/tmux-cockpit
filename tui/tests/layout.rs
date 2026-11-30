//! `cockpit-tui layout save|list|plan` (#1691) on a real tmux, a private `-L` server, never the
//! user's: the binary reads the server through `COCKPIT_TMUX` and writes under its own
//! `XDG_STATE_HOME`.
mod fake;

use serde_json::{Value, json};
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
        // the agent list cockpit.tmux sets: a pane is Claude Code's only if it names claude (#1359)
        ok.then(|| r.tmux(&["set-option", "-g", "@cockpit_agents_glob", "|claude|"]));
        ok.then_some(r)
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
    let (claude, _) = r.pane(&["new-window", "-t", "alpha:"], "claude", "c", &[]);
    // the hooks' marks: @panestate, so the config dir they saw counts
    for (opt, val) in [
        ("@panestate", "idle"),
        ("@cockpit_session", ID),
        ("@cockpit_cfg", "/x/.claude-work"),
        ("@cockpit_role", "api"),
    ] {
        r.tmux(&["set-option", "-p", "-t", &claude, opt, val]);
    }
    // hooks that saw no config dir: the account is unknown, never the default
    let (unseen, _) = r.pane(&["new-window", "-t", "alpha:"], "claude", "c", &[]);
    for (opt, val) in [("@panestate", "idle"), ("@cockpit_cfg_unseen", "1")] {
        r.tmux(&["set-option", "-p", "-t", &unseen, opt, val]);
    }
    let (_, ssh_argv) = r.pane(&["new-session", "-s", "beta"], "ssh", "s", &["-p", "2222", "u@h"]);

    let out = r.layout(&["save"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let said = text(&out.stdout);
    assert!(said.ends_with(": 2 sessions, 4 windows, 5 panes (2 claude, 1 ssh)\n"), "{said}");
    let saves = r.saves();
    assert_eq!(saves.len(), 1);
    let v: Value = serde_json::from_str(&std::fs::read_to_string(&saves[0]).unwrap()).unwrap();
    let s = &v["sessions"];
    assert_eq!((s[0]["name"].as_str(), s[1]["name"].as_str()), (Some("alpha"), Some("beta")));
    let first = &s[0]["windows"][0];
    assert_eq!((&first["index"], &first["name"]), (&json!(0), &json!("main")));
    // renamed by hand above; the others tmux names after their program
    let auto: Vec<&Value> = [&s[0]["windows"][0], &s[0]["windows"][1], &s[0]["windows"][2], &s[1]["windows"][0]]
        .iter()
        .map(|w| &w["auto_name"])
        .collect();
    assert_eq!(auto, [&json!(false), &json!(true), &json!(true), &json!(true)]);
    let p = &first["panes"];
    assert_eq!((&p[0]["index"], &p[1]["index"]), (&json!(0), &json!(1)));
    assert_eq!((&p[0]["cwd"], &p[1]["cwd"]), (&json!(r.dir.join("a")), &Value::Null));
    assert_eq!(p[0]["run"], Value::Null);
    assert!(first["layout"].as_str().is_some_and(|l| !l.is_empty()), "{first}");
    let c = &s[0]["windows"][1]["panes"][0];
    assert_eq!(c["cwd"], json!(r.dir.join("c")));
    assert_eq!(c["role"], "api");
    assert_eq!(c["run"], json!({ "claude": { "session": ID, "config": "/x/.claude-work" } }));
    let u = &s[0]["windows"][2]["panes"][0];
    assert_eq!(u["run"], json!({ "claude": { "session": null, "config": null } }));
    // the argv is the foreground job's, read from /proc; with no /proc it cannot be read
    let argv = if Path::new("/proc/self").is_dir() {
        json!(ssh_argv)
    } else {
        Value::Null
    };
    assert_eq!(s[1]["windows"][0]["panes"][0]["run"], json!({ "ssh": { "argv": argv } }));

    let name = saves[0].file_name().unwrap().to_string_lossy().into_owned();
    let again = r.layout(&["save"]);
    assert_eq!(text(&again.stdout), format!("same as {name}\n"), "{}", text(&again.stderr));
    assert_eq!(r.saves().len(), 1);

    let list = text(&r.layout(&["list"]).stdout);
    assert!(list.starts_with(&format!("{name}\tmanual\t")), "{list}");
    assert_eq!(list.lines().count(), 1);
}

/// The folder is made and held before tmux is read, so it is there, with no save in it.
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
    assert_eq!(text(&out.stderr), "cockpit-tui: layout: tmux is not reachable\n");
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
    fake::stub_tmux(
        &stub,
        "case \"$*\" in *list-panes*) echo row ;; *@cockpit_agents_glob*) exit 1 ;; esac\n",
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
