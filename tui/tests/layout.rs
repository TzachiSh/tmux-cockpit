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
