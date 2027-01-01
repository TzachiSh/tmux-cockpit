//! `cockpit-tui resume running|command` (#1691 task 2, #1719, #1796, #1746) on a real tmux, a private
//! `-L` server, never the user's: the binary reads the server through `COCKPIT_TMUX`.
mod fake;

use std::path::{Path, PathBuf};
use std::process::Command;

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

    fn own(&self) -> String {
        format!("tmux -L {}", self.sock)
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

impl Drop for Rig {
    fn drop(&mut self) {
        self.server.stop();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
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

/// #2671: the claude a restart resumes, COCKPIT_CLAUDE: it writes its arguments to `resumed`, then
/// by the file `mode`: `fail` says why and exits 1, as `claude --resume` of a conversation it
/// cannot find does, `quiet` runs on with no SessionStart, `gone` exits 0 at once, which closes
/// the pane, `kill` dies by SIGKILL, and else it writes the new claude's mark, as its SessionStart
/// would, and its account mod's draft mark, 1 s later with `late`, and runs on.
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
            "  late) late=1 ;;\n",
            "esac\n",
            // its own server by its socket, as TMUX names it: never a tmux found by name alone
            "tmux -S \"${{TMUX%%,*}}\" set-option -p -t \"$TMUX_PANE\" @cockpit_claude_pid 9:99\n",
            "[ -z \"$late\" ] || sleep 1\n",
            "tmux -S \"${{TMUX%%,*}}\" set-option -p -t \"$TMUX_PANE\" @cockpit_draft '0 9:99'\n",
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
        let out = self.restart_cmd(tmux, env, args).output().unwrap();
        (out.status.code(), text(&out.stdout), text(&out.stderr))
    }

    /// The command [`Rig::restart_env`] runs.
    fn restart_cmd(&self, tmux: &str, env: &[(&str, &Path)], args: &[&str]) -> Command {
        let state = self.dir.join("state");
        let managed = self.dir.join("managed");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::create_dir_all(&managed).unwrap();
        let mut c = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"));
        c.arg("resume")
            .arg("restart")
            .args(args)
            .env("COCKPIT_TMUX", tmux)
            .env("COCKPIT_LOG", self.dir.join("tui.log"))
            .env("HOME", &self.dir)
            .env("XDG_STATE_HOME", &state)
            .env("COCKPIT_MANAGED_DIR", &managed)
            .env("COCKPIT_CLAUDE", resumed_claude(self))
            .envs(env.iter().copied())
            .env_remove("TMUX");
        c
    }

    /// The pane's process, which a respawn replaces.
    fn pid(&self, pane: &str) -> String {
        self.tmux(&["display-message", "-p", "-t", pane, "#{pane_pid}"])
    }

    /// #2671: names process `claude` as `pane`'s claude in `@cockpit_claude_pid`, as its
    /// SessionStart does, and sets the account mod's draft mark `<draft> <that name>`: `0` no
    /// unsent or queued text, `1` some.
    fn mark(&self, pane: &str, claude: &str, draft: &str) {
        let m = fake::proc_mark(claude);
        self.tmux(&["set-option", "-p", "-t", pane, "@cockpit_claude_pid", &m]);
        self.tmux(&["set-option", "-p", "-t", pane, "@cockpit_draft", &format!("{draft} {m}")]);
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
    // flags of 12 KB, as a config typed on the command line: tmux takes 16 KB in one call
    let config = format!(r#"{{"mcpServers":{{"a":{{"command":"{}"}}}}}}"#, "x".repeat(12_000));
    std::fs::write(r.dir.join("config"), &config).unwrap();
    let d = r.dir.display();
    r.tmux(&[
        "respawn-pane",
        "-k",
        "-t",
        &pane,
        &format!("exec {d}/claude {d}/hold.sh --mcp-config \"$(cat {d}/config)\""),
    ]);
    let (b, h) = (format!("{d}/claude"), format!("{d}/hold.sh"));
    fake::settle(&r.sock, &pane, "claude", &[&b, &h, "--mcp-config", &config]);
    r.mark(&pane, &r.pid(&pane), "0");
    let was = r.pid(&pane);
    let (code, out, err) = r.restart(&[&pane]);
    assert_eq!(
        (code, out.as_str(), err),
        (Some(0), "", format!("cockpit: {pane} restarted and resumed session 0b5e7c1a\n"))
    );
    let resumed = std::fs::read_to_string(r.dir.join("resumed")).unwrap_or_default();
    assert_eq!(resumed, format!("--mcp-config\n{config}\n--resume\n{ID}\n"));
    assert_ne!(r.pid(&pane), was, "the same pane runs a new process");
    assert_eq!(
        r.tmux(&["show-options", "-pv", "-t", &pane, "remain-on-exit"]),
        "",
        "unset once the claude is there"
    );
    assert_eq!(r.tmux(&["show-options", "-pv", "-t", &pane, "@cockpit_session"]), ID);
    // #2671: the mark the new claude's start note reads, its process; this stand-in runs no hook,
    // so it stays
    assert_eq!(r.tmux(&["show-options", "-pv", "-t", &pane, "@cockpit_restarted"]), r.pid(&pane));
}

/// #2868: a pane the account mod bills to 3 is billed to 3 again once it restarted, with 3's token file
/// and nothing said, also when its terminal is closed while it waits for the account mod, as then each
/// write to it fails. One whose token file the mod would refuse is left as it is.
#[test]
fn a_restart_bills_the_pane_to_the_account_it_billed_before() {
    let Some(r) = Rig::start("restartbill") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let pane = claude_pane(&r, ID);
    let was = r.pid(&pane);
    std::fs::create_dir_all(r.dir.join(".claude-3/projects")).unwrap();
    let cfg = r.dir.join("cfg");
    let tokens = cfg.join("tmux-cockpit/tokens");
    let file = tokens.join("3");
    let bill = |f: &str| r.tmux(&["display-message", "-p", "-t", &pane, f]);
    for (o, v) in [
        ("@cockpit_bill", "3"),
        ("@cockpit_bill_file", "/old"),
        ("@cockpit_bill_said", "on 3"),
    ] {
        r.tmux(&["set-option", "-p", "-t", &pane, o, v]);
    }
    let restart = || r.restart_env(&r.own(), &[("XDG_CONFIG_HOME", &cfg)], &[&pane]);
    let (code, _, err) = restart();
    assert_eq!(code, Some(1), "{err}");
    assert!(err.contains("could not bill it so again: 3's setup-token file at"), "{err}");
    assert_eq!(
        (r.pid(&pane), bill("#{@cockpit_bill}")),
        (was.clone(), "3".into()),
        "left as it was"
    );

    std::fs::create_dir_all(&tokens).unwrap();
    std::fs::write(&file, "sk-ant-oat01-fake\n").unwrap();
    let mode = |p: &Path, m| std::fs::set_permissions(p, std::os::unix::fs::PermissionsExt::from_mode(m)).unwrap();
    mode(&tokens, 0o700);
    mode(&file, 0o600);
    let (code, _, err) = restart();
    let said = format!("cockpit: {pane} restarted, billed to 3 again and resumed session 0b5e7c1a\n");
    assert_eq!((code, err), (Some(0), said));
    assert_ne!(r.pid(&pane), was, "restarted");
    assert_eq!(
        bill("#{@cockpit_bill} #{@cockpit_bill_file} [#{@cockpit_bill_said}]"),
        format!("3 {} []", file.display())
    );

    // the next restart is of the claude the last one started, its marks its own again
    let (b, h) = (
        r.dir.join("claude").display().to_string(),
        r.dir.join("hold.sh").display().to_string(),
    );
    r.tmux(&["respawn-pane", "-k", "-t", &pane, &format!("exec {b} {h}")]);
    fake::settle(&r.sock, &pane, "claude", &[&b, &h]);
    r.mark(&pane, &r.pid(&pane), "0");
    // and its own turn over, as the restart ended the state of the claude before
    r.tmux(&["set-option", "-p", "-t", &pane, "@panestate", "done"]);
    std::fs::write(r.dir.join("mode"), "late").unwrap();
    let full = || std::fs::OpenOptions::new().write(true).open("/dev/full").unwrap();
    let ended = r
        .restart_cmd(&r.own(), &[("XDG_CONFIG_HOME", &cfg)], &[&pane])
        .stdout(full())
        .stderr(full())
        .status()
        .unwrap();
    assert_eq!(
        (ended.code(), bill("#{@cockpit_bill}")),
        (Some(0), "3".into()),
        "its terminal is gone"
    );
}

/// #3070: `resume restart` ends a claude whose `SessionEnd` hook comes late, after the new claude's
/// start: a copy of bash named claude, which runs the real `agent-state sub-end` 1 s after the
/// respawn hung it up. What the new claude wrote on the pane stays.
#[test]
fn a_late_end_of_the_claude_a_restart_ended_leaves_the_new_claudes_pane() {
    let Some(r) = Rig::start("lateend") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let d = r.dir.display().to_string();
    let state = Path::new(env!("CARGO_MANIFEST_DIR")).join("../scripts/agent-state");
    let pane = claude_pane(&r, ID);
    let hold = r.dir.join("late.sh");
    let end = r.dir.join("end.json");
    std::fs::write(
        &end,
        format!(r#"{{"hook_event_name":"SessionEnd","session_id":"{ID}","reason":"other"}}"#),
    )
    .unwrap();
    std::fs::write(
        &hold,
        format!(
            concat!(
                "trap 'sleep 1; CLAUDE_PID=$$ CLAUDE_CONFIG_DIR=\"{d}/.claude-2\" COCKPIT_TMUX=\"{own}\" COCKPIT_TUI_BIN=\"{tui}\" ",
                "\"{state}\" sub-end < \"{end}\" > \"{d}/said\" 2>&1; : > \"{d}/ended\"; exit' HUP\n",
                "while :; do sleep 0.1; done\n"
            ),
            d = d,
            tui = env!("CARGO_BIN_EXE_cockpit-tui"),
            state = state.display(),
            end = end.display(),
            own = r.own()
        ),
    )
    .unwrap();
    let (b, h) = (r.dir.join("claude").display().to_string(), hold.display().to_string());
    r.tmux(&["respawn-pane", "-k", "-t", &pane, "-c", &d, &format!("exec {b} {h}")]);
    fake::settle(&r.sock, &pane, "claude", &[&b, &h]);
    r.mark(&pane, &r.pid(&pane), "0");
    let (code, _, err) = r.restart(&[&pane]);
    assert_eq!(code, Some(0), "{err}");
    // as the new claude's first prompt and its folder do
    r.tmux(&["set-option", "-p", "-t", &pane, "@panestate", "running"]);
    r.tmux(&["set-option", "-p", "-t", &pane, "@cockpit_dir", &d]);
    for _ in 0..200 {
        if r.dir.join("ended").exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(r.dir.join("ended").exists(), "the old claude's end hook ran");
    let has = r.tmux(&[
        "display-message",
        "-p",
        "-t",
        &pane,
        "#{@cockpit_claude_pid}|#{@panestate}|#{@cockpit_dir}",
    ]);
    let said = std::fs::read_to_string(r.dir.join("said")).unwrap_or_default();
    assert_eq!(has, format!("9:99|running|{d}"), "the end hook said {said:?}");
}

/// #2671: the board's R passes the claude its row showed, `--seen <pid>/<session>/<claude>`: the same claude
/// restarts, and a pane that runs another claude by the last read before the write, as one
/// restarted since the key press, or quit and resumed in the same shell (#2986), is left as it is, in
/// words that say so.
#[test]
fn a_restart_leaves_a_pane_that_runs_another_claude_than_when_the_key_was_pressed() {
    let Some(r) = Rig::start("restartseen") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let p = claude_pane(&r, ID);
    let was = r.pid(&p);
    let claude = fake::proc_mark(&was);
    let restarted = format!("{}/{ID}/{claude}", u32::MAX);
    let resumed = format!("{was}/{ID}/{}:1", u32::MAX);
    let said = format!("{p} changed meanwhile, so nothing was done. Look, then try again\n");
    let why = format!("cockpit-tui: resume: {p} runs another claude than when it was read: nothing changed\n{said}");
    for other in [&restarted, &resumed] {
        assert_eq!(r.restart(&[&p, "--seen", other]), (Some(1), String::new(), why.clone()));
    }
    assert_eq!(r.pid(&p), was, "nothing restarted");
    // the same claude in another session, as after /clear: no other claude, and no restart
    let cleared = format!("{was}/0b5e7c1a-3f2d-4e8b-9a6c-0000000000ff/{claude}");
    let why = format!(
        "cockpit-tui: resume: {p} is in another session than when it was read, as after /clear or /resume, so it was not restarted: nothing changed, try again\n{said}"
    );
    assert_eq!(r.restart(&[&p, "--seen", &cleared]), (Some(1), String::new(), why));
    let seen = format!("{was}/{ID}/{claude}");
    let (code, out, err) = r.restart(&[&p, "--seen", &seen]);
    assert_eq!(
        (code, out.as_str(), err),
        (Some(0), "", format!("cockpit: {p} restarted and resumed session 0b5e7c1a\n"))
    );
}

/// #2969: two claudes in one shell, the older one in front and the newer stopped with ^Z. While
/// the hooks' marks name the one behind, whose session the pane holds, a restart leaves the pane as
/// it is, with a yes to all too. Once they name the one in front, as at its next prompt, it still
/// leaves the pane, as the one behind would end too (#2975), and goes once that one is closed.
#[test]
fn with_two_claudes_in_one_shell_a_restart_waits_until_the_one_in_front_is_named_and_alone() {
    let Some(r) = Rig::start("restarttwo") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let bin = r.dir.join("claude");
    fake::copy_exec(Path::new("/bin/bash"), &bin);
    // bash, which goes by its own name only when that is sh, and not sleep: a coreutils that is one
    // program for all its commands (uutils) refuses a name it does not know. The sleep in the script
    // runs under its own name. Two commands, as in claude_pane
    std::fs::write(r.dir.join("hold.sh"), "sleep 300; :\n").unwrap();
    let (b, d) = (bin.display().to_string(), r.dir.display().to_string());
    let sh = "exec bash --norc --noprofile -i";
    let pane = r.tmux(&["new-window", "-d", "-P", "-F", "#{pane_id}", "-t", "t:", "-c", &d, sh]);
    fake::settle(&r.sock, &pane, "bash", &["bash", "--norc", "--noprofile", "-i"]);
    let shell = r.pid(&pane);
    // the claudes under the shell, `<pid> <state>` each, oldest first, once `want` holds of them
    type Claudes = Vec<(String, String)>;
    let wait = |want: &dyn Fn(&Claudes) -> bool| -> Claudes {
        for _ in 0..500 {
            let out = Command::new("ps")
                .args(["-o", "pid=,stat=,comm=", "--ppid", &shell])
                .output()
                .unwrap();
            let mut l: Claudes = text(&out.stdout)
                .lines()
                .map(|l| l.split_whitespace().collect::<Vec<_>>())
                .filter(|w| w.get(2) == Some(&"claude"))
                .map(|w| (w[0].to_string(), w[1].to_string()))
                .collect();
            l.sort_by_key(|(p, _)| p.parse::<u64>().unwrap_or(0));
            if want(&l) {
                return l;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("the claudes never got there: {}", r.tmux(&["capture-pane", "-p", "-t", &pane]));
    };
    let front = |s: &str| s.contains('+');
    r.tmux(&["send-keys", "-t", &pane, &format!("{b} hold.sh"), "Enter"]);
    let older = wait(&|l| l.len() == 1 && front(&l[0].1))[0].0.clone();
    r.tmux(&["send-keys", "-t", &pane, "C-z"]);
    wait(&|l| l.len() == 1 && l[0].1.starts_with('T'));
    r.tmux(&["send-keys", "-t", &pane, &format!("{b} hold.sh"), "Enter"]);
    let newer = wait(&|l| l.iter().any(|(p, s)| *p != older && front(s)))
        .into_iter()
        .find(|(p, _)| *p != older)
        .unwrap()
        .0;
    r.tmux(&["send-keys", "-t", &pane, "C-z"]);
    wait(&|l| l.len() == 2 && l.iter().all(|(_, s)| s.starts_with('T')));
    r.tmux(&["send-keys", "-t", &pane, "fg %1", "Enter"]);
    wait(&|l| l.iter().any(|(p, s)| *p == older && front(s)));

    claude_opts(&r, &pane, ID);
    r.mark(&pane, &newer, "0");
    let (code, _, err) = r.restart(&[&pane, "--yes"]);
    assert_eq!(code, Some(1), "{err}");
    assert!(err.contains("another program is in front of its claude"), "{err}");
    assert_eq!(r.pid(&pane), shell, "nothing restarted");
    r.mark(&pane, &older, "0");
    let (code, _, err) = r.restart(&[&pane, "--yes"]);
    assert_eq!(code, Some(1), "{err}");
    assert!(
        err.contains("its shell also holds another claude, stopped or in the background"),
        "{err}"
    );
    assert_eq!(r.pid(&pane), shell, "nothing restarted");
    // the one behind closed
    assert!(Command::new("kill").args(["-KILL", &newer]).status().unwrap().success());
    wait(&|l| l.len() == 1);
    let (code, _, err) = r.restart(&[&pane, "--yes"]);
    assert_eq!(code, Some(0), "{err}");
    assert_ne!(r.pid(&pane), shell, "restarted");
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
        "cockpit-tui: resume: {pane} was not restarted: it holds unsent or queued text, and a restart loses any such text: pass --yes=dropped --yes=text to restart it anyway\n{pane} would lose something. Press the key again to see what, then decide\n"
    );
    assert_eq!(r.restart(&[&pane, "--yes=dropped"]), (Some(1), String::new(), why));
    assert_eq!(r.pid(&pane), was, "nothing restarted");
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
    let why = format!(
        "cockpit-tui: resume: {p} was not restarted: it holds unsent or queued text: pass --yes=text to restart it anyway\n{p} would lose something. Press the key again to see what, then decide\n"
    );
    assert_eq!(r.restart_by(&shim, &[&p]), (Some(1), String::new(), why));
    assert_eq!(r.pid(&p), was, "nothing restarted");
    // #2671: the mark rides the gated respawn, so a pane left as it is gets none
    assert_eq!(r.tmux(&["show-options", "-pqv", "-t", &p, "@cockpit_restarted"]), "", "no mark");
}

/// #3009: the plugin's format `@cockpit_lent` and `data::lent` are one rule: for each saved command
/// tmux and Rust give the same answer.
#[test]
fn the_format_and_the_board_agree_on_whose_state_a_pane_holds() {
    let Some(r) = Rig::start("lent") else {
        eprintln!("SKIP: no tmux to start a private server");
        return;
    };
    let conf = include_str!("../../scripts/lib/statusbar.conf");
    let line = conf.lines().find_map(|l| l.strip_prefix("set -g @cockpit_lent \"")).unwrap();
    r.tmux(&["set-option", "-g", "@cockpit_lent", line.strip_suffix('"').unwrap()]);
    fake::settle(&r.sock, "t:", "sleep", &["sleep", "300"]);
    let sets = [
        ("", "", "0"),
        ("1:2", "", "0"),
        ("1:2", "sleep", "0"),
        ("sandbox:1:2", "sleep", "0"),
        ("sandbox:1:2", "", "1"),
        ("", "claude", "1"),
        ("1:2", "Sleep", "1"),
        ("1:2", "a,b}#{pid}", "1"),
    ];
    for (named, stored, lent) in sets {
        r.tmux(&["set-option", "-p", "-t", "t:", "@cockpit_claude_pid", named]);
        r.tmux(&["set-option", "-p", "-t", "t:", "@cockpit_agent_cmd", stored]);
        let said = r.tmux(&["display-message", "-p", "-t", "t:", "#{E:@cockpit_lent}"]);
        assert_eq!(said, lent, "tmux on {named:?} and {stored:?}");
        assert_eq!(
            cockpit_tui::data::lent(named, stored, "sleep"),
            lent == "1",
            "Rust on {named:?} and {stored:?}"
        );
    }
}
