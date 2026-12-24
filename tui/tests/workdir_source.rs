//! #1343: `cockpit-tui workdir [--source] %N` on a real tmux, a private `-L` server, never the
//! user's (AGENTS.md): the board's format reads `@cockpit_dir` and `@cockpit_cwd` off the pane,
//! and `--source` names which candidate answered. #2118: `workdir --set <dir> %N` sets the pane's
//! folder and publishes its name.
mod fake;

use std::path::{Path, PathBuf};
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
    /// `None` where tmux is not there to run.
    fn new(tag: &str) -> Option<Rig> {
        let sock = format!("cockpit-wdsrc-{tag}-{}", std::process::id());
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(&sock);
        let _ = std::fs::remove_dir_all(&dir);
        for n in ["pane", "hook", "hand"] {
            std::fs::create_dir_all(dir.join(n)).unwrap();
        }
        let dir = dir.canonicalize().unwrap();
        // built first, so a start that fails or panics still removes the folder
        let mut r = Rig {
            server: fake::Server::new(&sock),
            sock,
            dir,
        };
        let pane = r.at("pane");
        let started = r.server.start(|c| {
            c.args(["new-session", "-d", "-s", "w", "-c", &pane, "sleep 300"]);
        });
        started.then_some(r)
    }

    fn at(&self, n: &str) -> String {
        self.dir.join(n).display().to_string()
    }

    fn tmux(&self, args: &[&str]) -> String {
        let out = Command::new("tmux").args(["-L", &self.sock]).args(args).output().unwrap();
        String::from_utf8_lossy(&out.stdout).trim_end().to_string()
    }

    /// A new pane in `pane`, marked as an agent's by the hooks, with `opts` set on it.
    fn agent(&self, opts: &[(&str, &str)]) -> String {
        let id = self.tmux(&["new-window", "-d", "-P", "-F", "#{pane_id}", "-c", &self.at("pane"), "sleep 300"]);
        self.tmux(&["set-option", "-p", "-t", &id, "@panestate", "running"]);
        for (k, v) in opts {
            self.tmux(&["set-option", "-p", "-t", &id, k, v]);
        }
        id
    }

    /// `cockpit-tui <args...>` on the rig's server, home and config dir.
    fn cmd(&self, args: &[&str]) -> Command {
        let s = self.dir.display();
        let mut c = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"));
        c.args(args)
            .env("COCKPIT_TMUX", format!("tmux -L {}", self.sock))
            .env("HOME", s.to_string())
            .env("CLAUDE_CONFIG_DIR", format!("{s}/.claude"))
            .env("XDG_STATE_HOME", format!("{s}/state"))
            .env_remove("COCKPIT_LOG")
            .env_remove("XDG_CACHE_HOME");
        c
    }

    /// [`Rig::cmd`] under COCKPIT_READONLY: its exit code and stdout.
    fn run(&self, args: &[&str]) -> (Option<i32>, String) {
        let o = self.cmd(args).env("COCKPIT_READONLY", "1").output().unwrap();
        (o.status.code(), String::from_utf8_lossy(&o.stdout).into_owned())
    }

    /// `workdir --set <dir> <pane>` with writes on: its exit code and stderr.
    fn set(&self, dir: &str, pane: &str) -> (Option<i32>, String) {
        said(self.cmd(&["workdir", "--set", dir, pane]).env_remove("COCKPIT_READONLY"))
    }

    /// The pane's `@cockpit_dir` and `@cockpit_folder`, as `dir|folder`.
    fn folder(&self, pane: &str) -> String {
        self.tmux(&["display-message", "-p", "-t", pane, "#{@cockpit_dir}|#{@cockpit_folder}"])
    }
}

/// tmux reads a new pane's folder empty until its process has taken the pane's terminal (#2690), so
/// each row reads once every pane of session w has one: the last row wants the pane's own.
#[test]
fn source_names_the_candidate_that_answered() {
    let Some(r) = Rig::new("src") else {
        eprintln!("SKIP: no tmux");
        return;
    };
    let (pane, hook, hand) = (r.at("pane"), r.at("hook"), r.at("hand"));
    // rows: name, the options on the pane, then what --source prints
    let rows = [
        (
            "a dir set by hand",
            vec![("@cockpit_dir", hand.as_str()), ("@cockpit_cwd", hook.as_str())],
            format!("{hand}\tdeclared\n"),
        ),
        (
            "a dir the hooks wrote",
            vec![("@cockpit_dir", hook.as_str()), ("@cockpit_cwd", hook.as_str())],
            format!("{hook}\tsession\n"),
        ),
        ("no option at all", vec![], format!("{pane}\tpane-cwd\n")),
    ];
    for (name, opts, want) in rows {
        let id = r.agent(&opts);
        fake::folders(&r.sock, "=w");
        assert_eq!(r.run(&["workdir", "--source", &id]), (Some(0), want), "{name}");
    }
}

#[test]
fn without_the_flag_workdir_prints_the_folder_alone() {
    let Some(r) = Rig::new("plain") else {
        eprintln!("SKIP: no tmux");
        return;
    };
    let id = r.agent(&[("@cockpit_dir", &r.at("hand")), ("@cockpit_cwd", &r.at("hook"))]);
    assert_eq!(r.run(&["workdir", &id]), (Some(0), format!("{}\n", r.at("hand"))));
}

/// A hand-set dir since removed: the hooks' cwd answers before the pane's launch dir.
#[test]
fn a_dangling_declared_dir_falls_to_the_hooks_cwd() {
    let Some(r) = Rig::new("dangle") else {
        eprintln!("SKIP: no tmux");
        return;
    };
    let gone = r.at("gone");
    let id = r.agent(&[("@cockpit_dir", &gone), ("@cockpit_cwd", &r.at("hook"))]);
    assert_eq!(r.run(&["workdir", &id]), (Some(0), format!("{}\n", r.at("hook"))));
}

/// #2118: `workdir --set` makes a folder the pane's own and publishes @cockpit_folder, the name of
/// the folder the board then picks, in one call. A folder apart from the hooks' cwd is declared and
/// names itself. The hooks' cwd ranks below a git tree the agent's commands reached a moment ago, so
/// setting it publishes that tree's name. `workdir` names the same folder after each.
#[test]
fn set_publishes_the_name_of_the_folder_the_board_then_picks() {
    let Some(r) = Rig::new("set") else {
        eprintln!("SKIP: no tmux");
        return;
    };
    let (hook, hand) = (r.at("hook"), r.at("hand"));
    let (id, tree) = reached_a_tree(&r, &hook);
    let after = |dir: &str| (r.set(dir, &id), r.folder(&id), r.run(&["workdir", &id]));
    let ok = (Some(0), String::new());
    assert_eq!(
        after(&hand),
        (ok.clone(), format!("{hand}|hand"), (Some(0), format!("{hand}\n"))),
        "a folder apart from the hooks' cwd"
    );
    assert_eq!(
        after(&hook),
        (ok, format!("{hook}|zz-tree"), (Some(0), format!("{tree}\n"))),
        "the hooks' cwd, below a tree the agent reached a moment ago"
    );
}

/// #2159: a claude behind a wrapper whose hooks never ran, so its pane has no @panestate and runs
/// the wrapper, with Claude Code's version-shaped title under it. The tree is read through `ps`
/// here, as where /proc cannot be walked, and the `ps` logs each call. `workdir --set` counts the
/// pane an agent's by the board's own test, the tree included, as `workdir` does: setting the
/// hooks' cwd publishes the name of the tree the agent reached a moment ago, the folder `workdir`
/// prints, and the set's read asked `ps` once.
#[test]
fn set_counts_an_agent_in_the_process_tree_as_workdir_does() {
    let Some(r) = Rig::new("settree") else {
        eprintln!("SKIP: no tmux");
        return;
    };
    let hook = r.at("hook");
    let (id, tree) = reached_a_tree(&r, &hook);
    // no hook ran in the pane
    r.tmux(&["set-option", "-p", "-u", "-t", &id, "@panestate"]);
    let pid = r.tmux(&["display-message", "-p", "-t", &id, "#{pane_pid}"]);
    let (bin, calls) = (r.dir.join("bin"), r.dir.join("ps-calls"));
    std::fs::create_dir_all(&bin).unwrap();
    let ps = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\necho '4999999 {pid} 2.1.300'\n",
        calls.display()
    );
    fake::write_exec(&bin.join("ps"), &ps);
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
    let noproc = r.dir.join("noproc");
    let set = said(
        r.cmd(&["workdir", "--set", &hook, &id])
            .env("PATH", &path)
            .env("COCKPIT_PROC_DIR", &noproc)
            .env_remove("COCKPIT_READONLY"),
    );
    let asked = std::fs::read_to_string(&calls).unwrap_or_default();
    let wd = r
        .cmd(&["workdir", &id])
        .env("PATH", &path)
        .env("COCKPIT_PROC_DIR", &noproc)
        .env("COCKPIT_READONLY", "1")
        .output()
        .unwrap();
    assert_eq!(
        (set, r.folder(&id), asked.as_str(), String::from_utf8_lossy(&wd.stdout).into_owned()),
        (
            (Some(0), String::new()),
            format!("{hook}|zz-tree"),
            "-axww -o pid=,ppid=,comm=\n",
            format!("{tree}\n")
        )
    );
}

/// A pane in the rig's `pane` folder that the hooks marked as running session ID, with `hook` its
/// @cockpit_dir and @cockpit_cwd, whose agent ran `cd <tree> && make` a moment ago: the pane and
/// `<tree>`, a work tree's top as data::activein reads one, a .git folder holding HEAD.
fn reached_a_tree(r: &Rig, hook: &str) -> (String, String) {
    const ID: &str = "11111111-2222-4333-8444-555555555555";
    let tree = r.at("zz-tree");
    std::fs::create_dir_all(format!("{tree}/.git")).unwrap();
    std::fs::write(format!("{tree}/.git/HEAD"), "ref: refs/heads/main\n").unwrap();
    let tp = format!("{}/.claude/projects/-zz/{ID}.jsonl", r.dir.display());
    std::fs::create_dir_all(Path::new(&tp).parent().unwrap()).unwrap();
    let now = Command::new("date").args(["-u", "+%Y-%m-%dT%H:%M:%S.000Z"]).output().unwrap();
    let call = serde_json::json!({"type": "tool_use", "id": "u1", "name": "Bash",
        "input": {"command": format!("cd {tree} && make")}});
    let row = serde_json::json!({"type": "assistant", "timestamp": String::from_utf8_lossy(&now.stdout).trim(),
        "cwd": hook, "message": {"content": [call]}});
    std::fs::write(&tp, format!("{row}\n")).unwrap();
    let id = r.agent(&[
        ("@cockpit_dir", hook),
        ("@cockpit_cwd", hook),
        ("@cockpit_session", ID),
        ("@cockpit_transcript", &tp),
    ]);
    (id, tree)
}

/// A command's exit code and stderr.
fn said(c: &mut Command) -> (Option<i32>, String) {
    let o = c.output().unwrap();
    (o.status.code(), String::from_utf8_lossy(&o.stderr).into_owned())
}

/// The one line `workdir --set` refuses `dir` with (#2118).
fn refused(dir: &str) -> String {
    format!("cockpit-tui: workdir --set: {dir:?} is not an absolute path to a folder, or holds a control character\n")
}

/// #2118: `workdir --set` takes only an absolute path to a folder that is there. A relative path
/// and a gone one each exit 2 with one line on stderr, and nothing is set.
#[test]
fn set_refuses_a_relative_folder_and_one_not_there() {
    let Some(r) = Rig::new("setno") else {
        eprintln!("SKIP: no tmux");
        return;
    };
    let hook = r.at("hook");
    let id = r.agent(&[("@cockpit_dir", &hook), ("@cockpit_cwd", &hook)]);
    for bad in ["hand".to_string(), r.at("gone")] {
        assert_eq!(
            (r.set(&bad, &id), r.folder(&id)),
            ((Some(2), refused(&bad)), format!("{hook}|")),
            "{bad}"
        );
    }
}

/// #2118: `workdir --set` refuses a folder that is there but holds a control character, as the
/// session hook refuses one: tmux and the board's read would turn its newline into a space. Exit
/// 2 with one line, the newline escaped, and nothing is set.
#[test]
fn set_refuses_a_folder_with_a_control_character() {
    let Some(r) = Rig::new("setctl") else {
        eprintln!("SKIP: no tmux");
        return;
    };
    let hook = r.at("hook");
    let id = r.agent(&[("@cockpit_dir", &hook), ("@cockpit_cwd", &hook)]);
    let bad = r.at("a\nb");
    std::fs::create_dir_all(&bad).unwrap();
    assert_eq!((r.set(&bad, &id), r.folder(&id)), ((Some(2), refused(&bad)), format!("{hook}|")));
}

/// #2118: `workdir --set` writes only for a pane whose read answered for itself, the test
/// `one_row` and `label_of` make of their reads (`pane_answer`). A tmux that answers
/// `display-message -t %N` with another pane's row gets exit 1 and one line, and neither pane gets
/// a dir or a name. The stub logs each call it takes: the read reached it, and no write came.
#[test]
fn set_writes_nothing_when_tmux_answers_for_another_pane() {
    let Some(r) = Rig::new("setother") else {
        eprintln!("SKIP: no tmux");
        return;
    };
    let (a, b) = (r.agent(&[]), r.agent(&[]));
    let (stub, log) = (r.dir.join("tmux-other"), r.dir.join("tmux-other.log"));
    let sock = &r.sock;
    fake::stub_tmux(
        &stub,
        &format!(
            "printf '%s\\n' \"$1 $2 $3 $4\" >> '{}'\n\
             [ \"$1\" = display-message ] && {{ shift 4; exec tmux -L {sock} -u display-message -p -t {b} \"$@\"; }}\n\
             exec tmux -L {sock} -u \"$@\"\n",
            log.display()
        ),
    );
    let hand = r.at("hand");
    let got = said(
        r.cmd(&["workdir", "--set", &hand, &a])
            .env("COCKPIT_TMUX", &stub)
            .env_remove("COCKPIT_READONLY"),
    );
    let calls = std::fs::read_to_string(&log).unwrap_or_default();
    assert_eq!(
        (got, calls, r.folder(&a), r.folder(&b)),
        (
            (Some(1), format!("cockpit-tui: workdir --set: tmux has no pane {a}\n")),
            format!("display-message -p -t {a}\n"),
            "|".to_string(),
            "|".to_string()
        )
    );
}

/// #2118: under COCKPIT_READONLY `workdir --set` exits 1 with the refused write's line, the exit
/// it gives for every failed read or write, and nothing is set.
#[test]
fn set_under_readonly_exits_1_and_sets_nothing() {
    let Some(r) = Rig::new("setro") else {
        eprintln!("SKIP: no tmux");
        return;
    };
    let (id, hand) = (r.agent(&[]), r.at("hand"));
    let got = said(r.cmd(&["workdir", "--set", &hand, &id]).env("COCKPIT_READONLY", "1"));
    assert_eq!(
        (got, r.folder(&id)),
        (
            (Some(1), "cockpit-tui: workdir --set: COCKPIT_READONLY is set\n".to_string()),
            "|".to_string()
        )
    );
}

#[test]
fn source_with_no_pane_or_a_bad_id_exits_2() {
    let Some(r) = Rig::new("usage") else {
        eprintln!("SKIP: no tmux");
        return;
    };
    for bad in [
        &["workdir", "--source"][..],
        &["workdir", "--source", "6"],
        &["workdir", "%1", "--source"],
    ] {
        assert_eq!(r.run(bad), (Some(2), String::new()), "{bad:?}");
    }
}
