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
    /// process, with the variables [`Rig::restart_env`] gives the command, each put back after.
    fn press(&self, pane: &cockpit_tui::data::Pane) -> Result<Option<cockpit_tui::board::ConfirmAsk>, String> {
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
        let got = cockpit_tui::board::restart_ask(pane);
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
