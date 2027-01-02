//! The data layer's caches, classifier and pane reads, driven through PATH
//! shims: no real tmux, no real ps, no clock assertion and no sleep. Every
//! fixture is a literal, so a failure names one behaviour and not the box.
mod fake;

use cockpit_tui::data::{Field, Pane, git_facts, list_panes};
use fake::write_exec;

use std::path::PathBuf;

/// `vars` set under fake's lock, whose token this keeps, and put back when it drops.
struct Env<'a> {
    old: Vec<(&'static str, Option<String>)>,
    held: fake::Held<'a>,
}

impl<'a> Env<'a> {
    fn set(held: fake::Held<'a>, vars: &[(&'static str, String)]) -> Self {
        let old = vars.iter().map(|(k, _)| (*k, std::env::var(k).ok())).collect();
        for (k, v) in vars {
            // SAFETY: fake's environment lock is held for the whole lifetime of this guard.
            unsafe { fake::set_var(held.token(), k, v) };
        }
        Env { old, held }
    }
}

impl Drop for Env<'_> {
    fn drop(&mut self) {
        let held = self.held.token();
        for (k, v) in &self.old {
            // SAFETY: as above.
            unsafe {
                match v {
                    Some(v) => fake::set_var(held, k, v),
                    None => fake::remove_var(held, k),
                }
            }
        }
    }
}

/// PATH, HOME and COCKPIT_* are process-global while cargo runs tests on threads, so
/// every rig holds fake's environment lock for its lifetime and puts the vars back.
pub struct Rig {
    dir: PathBuf,
    /// held for its Drop: it keeps fake's lock and puts the variables back
    _env: Env<'static>,
}

impl Rig {
    fn new(tag: &str) -> Rig {
        // the runner unset the caller's log, cache and state, which a lookup uses (#1066);
        // checked under the lock, as every write of the environment here is (#1089, #1110)
        let lock = fake::env_lock();
        fake::checked_state_held(&lock);
        let dir = std::env::temp_dir().join(format!("cockpit-tui-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        let d = dir.display().to_string();
        // capture-pane with no fixture is the dead-pane case: exit 1, no stdout. list-panes gives
        // the rows as each listing asks for them (#2718).
        fake::stub_tmux(
            &dir.join("bin/tmux"),
            &format!(
                "{listed}case \"$1\" in\n\
                 list-panes) listed \"$@\" < {d}/rows ;;\n\
                 show-option) case \"$*\" in *@cockpit_warn_5h*) echo 5h >> {d}/warn_reads; [ ! -e {d}/warn_fail_5h ] || exit 1; \
                 cat {d}/warn_5h 2>/dev/null || : ;; \
                 *@cockpit_warn_7d*) echo 7d >> {d}/warn_reads; [ ! -e {d}/warn_fail_7d ] || exit 1; \
                 cat {d}/warn_7d 2>/dev/null || : ;; \
                 *) printf '|claude|codex|aider|cursor|opencode|gemini|crush|' ;; esac ;;\n\
                 capture-pane) [ -f {d}/cap ] || exit 1; cat {d}/cap ;;\n\
                 esac\n",
                listed = fake::LISTED
            ),
        );
        write_exec(&dir.join("bin/ps"), &format!("#!/bin/sh\ncat {d}/ps\n"));
        write_exec(&dir.join("bin/claude"), &format!("#!/bin/sh\necho 1 >> {d}/forks\nprintf '[]'\n"));
        // git fails: loc and diff are another lane's business, and a real repo
        // under $TMPDIR would make these rows depend on the box.
        write_exec(&dir.join("bin/git"), "#!/bin/sh\nexit 1\n");
        std::fs::write(dir.join("rows"), "").unwrap();
        std::fs::write(dir.join("ps"), "").unwrap();
        let env = Env::set(
            fake::Held::Own(lock),
            &[
                ("PATH", format!("{d}/bin:{}", std::env::var("PATH").unwrap_or_default())),
                ("COCKPIT_TMUX", format!("{d}/bin/tmux")),
                // no proc under it: the walk falls back to the fake `ps`, not the box's pids
                ("COCKPIT_PROC_DIR", format!("{d}/proc")),
                ("HOME", d),
                ("COCKPIT_READONLY", "1".into()),
            ],
        );
        fake::assert_claude_is_the_rigs(&dir);
        Rig { dir, _env: env }
    }

    /// The fake's list-panes rows, each padded to FIELDS' count as tmux prints it (#1374).
    fn rows(&self, rows: &[String]) {
        let padded: Vec<String> = rows.iter().map(String::as_str).map(fake::board_whole).collect();
        self.rows_as_is(&padded);
    }

    /// The rows as given, unpadded: only for a row deliberately short of FIELDS (#1374),
    /// never a second way to write a normal row.
    fn rows_as_is(&self, rows: &[String]) {
        std::fs::write(self.dir.join("rows"), rows.join("\n") + "\n").unwrap();
    }

    /// `$HOME/.claude/projects/<slug>/<sess>.jsonl`; the slug of `/w` is `-w`.
    fn transcript(&self, sess: &str, body: &str) -> PathBuf {
        self.transcript_in("-w", sess, body)
    }

    fn transcript_in(&self, slug: &str, sess: &str, body: &str) -> PathBuf {
        self.transcript_under(".claude", slug, sess, body)
    }

    /// `$HOME/<cfg>/projects/<slug>/<sess>.jsonl`: a transcript of the account whose dir is `cfg`.
    fn transcript_under(&self, cfg: &str, slug: &str, sess: &str, body: &str) -> PathBuf {
        let dir = self.dir.join(format!("{cfg}/projects/{slug}"));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(format!("{sess}.jsonl"));
        std::fs::write(&p, body).unwrap();
        p
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn get<'a>(ps: &'a [Pane], id: &str) -> &'a Pane {
    ps.iter()
        .find(|p| p.id == id)
        .unwrap_or_else(|| panic!("{id} missing from {:?}", ps.iter().map(|p| &p.id).collect::<Vec<_>>()))
}

/// A real repo under $TMPDIR, with fake's environment lock held so no Rig's git shim is
/// on PATH, and the box's own git config kept out.
struct Repo {
    dir: PathBuf,
    /// held for its Drop: it keeps fake's lock and puts the git variables back
    _env: Env<'static>,
}

impl Repo {
    fn new(tag: &str) -> Repo {
        let lock = fake::env_lock();
        let vars = [("GIT_CONFIG_GLOBAL", "/dev/null".into()), ("GIT_CONFIG_NOSYSTEM", "1".into())];
        let env = Env::set(fake::Held::Own(lock), &vars);
        let dir = std::env::temp_dir().join(format!("cockpit-tui-git-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let r = Repo { dir, _env: env };
        r.git(&["init", "-q", "-b", "main", "."]);
        r.write("f", "a\n");
        r.git(&["add", "-A"]);
        r.git(&["-c", "user.name=t", "-c", "user.email=t@e", "commit", "-q", "-m", "init"]);
        r
    }

    /// git with TERM at its default and unblocked: the planted process filter is
    /// ended by a TERM from git, and with TERM ignored its `cat` and this git wait
    /// on each other for good (#1075).
    fn git(&self, args: &[&str]) -> std::process::Output {
        let mut c = std::process::Command::new("git");
        fake::at_default(&mut c, &[libc::SIGTERM]);
        c.arg("-C").arg(&self.dir).args(args).output().unwrap()
    }

    fn write(&self, name: &str, body: &str) {
        std::fs::write(self.dir.join(name), body).unwrap();
    }

    fn path(&self) -> String {
        self.dir.display().to_string()
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The agent owns its repo's config, and the board runs git in it: a planted
/// fsmonitor hook or filter driver must never run.
#[test]
fn planted_git_config_never_runs() {
    let r = Repo::new("plant");
    let marker = r.dir.join("../cockpit-tui-pwned-".to_string() + &std::process::id().to_string());
    let m = marker.display().to_string();
    let plant = |name: &str| {
        let p = r.dir.join(".git").join(name);
        write_exec(&p, &format!("#!/bin/sh\necho {name} >> '{m}'\ncat \"${{1:--}}\"\n"));
        p.display().to_string()
    };
    r.write("t", "a\n");
    r.write("g", "a\n");
    r.git(&["add", "t", "g"]);
    r.git(&["-c", "user.name=t", "-c", "user.email=t@e", "commit", "-q", "-m", "t"]);
    r.git(&["config", "core.fsmonitor", &plant("fsmonitor")]);
    r.git(&["config", "filter.evil.clean", &plant("filter")]);
    r.git(&["config", "filter.evil.required", "true"]);
    r.git(&["config", "filter.proc.process", &plant("process")]);
    r.git(&["config", "diff.evil.textconv", &plant("textconv")]);
    r.git(&["config", "diff.external", &plant("external")]);
    // a hook the config names, which core.hooksPath does not stop (git 2.54, #2895)
    r.git(&["config", "hook.evil.event", "post-index-change"]);
    r.git(&["config", "hook.evil.command", &plant("cfghook")]);
    r.write(".gitattributes", "f filter=evil\nt filter=proc\ng diff=evil\n");
    r.write("f", "a\nb\n");
    r.write("g", "b\n");
    // a tracked file touched but not changed: only a re-hash can tell, and it runs t's filter
    let touch = |secs: u64| {
        let t = std::time::SystemTime::now() + std::time::Duration::from_secs(secs);
        std::fs::File::options()
            .write(true)
            .open(r.dir.join("t"))
            .unwrap()
            .set_modified(t)
            .unwrap();
    };
    touch(100);

    // the control: plain git runs every plant, so each one is live
    r.git(&["ls-files", "-m"]);
    r.git(&["diff", "--numstat", "HEAD"]);
    // g alone: a patch of f would die in its required filter before reaching g
    r.git(&["diff", "HEAD", "--", "g"]);
    r.git(&["diff", "--no-ext-diff", "HEAD", "--", "g"]);
    r.git(&["-c", "core.hooksPath=/dev/null", "update-index", "--force-write-index"]);
    let ran = std::fs::read_to_string(&marker).unwrap_or_default();
    let hook = fake::git_runs_config_hooks().then_some("cfghook");
    for p in ["fsmonitor", "filter", "process", "textconv", "external"].into_iter().chain(hook) {
        assert!(ran.contains(p), "the {p} plant never fired: {ran:?}");
    }
    std::fs::remove_file(&marker).unwrap();
    touch(200); // the control's diff may have refreshed the real index

    let (_, pm, _) = git_facts(&r.path());
    // what the board draws of the tree: its changes and its commits (#3281)
    let work = cockpit_tui::data::fleet::work_of(&r.path(), &r.dir.join(".git").display().to_string());
    assert_eq!(work.commits.len(), 2);
    assert!(work.changes.is_some());
    // #454: tracked lines only; the untracked file is `?1 new`
    assert_eq!(diffstat(&[&r.path()]).0, "2\t1\t1\t+2 -1  ?1 new\n");
    assert!(
        !marker.exists(),
        "a fetch ran planted config: {:?}",
        std::fs::read_to_string(&marker)
    );
    // f gains a line, g changes one, and the untracked .gitattributes is the one new
    // file, its lines no longer counted (#454)
    assert_eq!(pm, "+2 -1  ?1 new", "the hardened diff still measures the tree");
}

fn diffstat(args: &[&str]) -> (String, i32) {
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .arg("diffstat")
        .args(args)
        .output()
        .unwrap();
    (String::from_utf8_lossy(&o.stdout).into_owned(), o.status.code().unwrap_or(-1))
}

// --- ended agents (#301) -----------------------------------------------------

// --- the prompt time past the 256 KB tail (#337) -----------------------------

/// A pane the Notification hook marked: state `state`, the hook's generic text.
fn hooked(id: &str, state: &str, sess: &str) -> String {
    fake::fields_row(&[
        (Field::Id, id),
        (Field::Wher, "w:0"),
        (Field::Name, "win"),
        (Field::Cmd, "claude"),
        (Field::State, state),
        (Field::Title, "-"),
        (Field::Msg, "Claude needs your permission"),
        (Field::Sess, sess),
        (Field::Path, "/w"),
        (Field::Pid, "100"),
        (Field::Review, "-"),
        (Field::Queued, "-"),
        (Field::Win, "@1"),
    ])
}

/// #2976: codex runs in front of a claude stopped with ^Z in the same shell, whose hooks' options
/// the pane still holds. The claude's done, text, session and title are not codex's, so the row has
/// none of them. Its wait for an answer stays, and names the claude, until that claude is gone. The
/// claude keeps its own with the shell in front, and under a wrapper that the agent list names. So
/// does one in a sandbox, whose process this /proc does not have (#3009).
#[test]
fn a_claude_behind_codex_lends_it_no_state_and_its_question_stays() {
    use cockpit_tui::data::State;
    let r = Rig::new("behindcodex");
    r.transcript("s1", &usage_row("claude-opus-4-5", [10, 0, 0, 0]));
    // the shell 100, the claude 101 and another agent 102, and the group in front of the terminal
    let tree = |claude_under: &str, front: &str| {
        std::fs::write(r.dir.join("ps"), format!("100 1 bash\n101 {claude_under} claude\n102 100 codex\n")).unwrap();
        for (pid, under, group) in [("100", "1", "100"), ("101", claude_under, "101"), ("102", "100", "102")] {
            let proc = r.dir.join("proc").join(pid);
            std::fs::create_dir_all(&proc).unwrap();
            let stat = format!("{pid} (x) S {under} {group} 100 0 {front} 0 0 0 0 0 0 0 0 0 20 0 1 0 5 0 0\n");
            std::fs::write(proc.join("stat"), stat).unwrap();
        }
    };
    let of = |cmd: &str, state: &str, mark: &str, stored: &str| {
        let named = [
            (Field::Cmd.i(), cmd),
            (Field::ClaudePid.i(), mark),
            (Field::AgentCmd.i(), stored),
            (Field::AgentName.i(), "the claude's title"),
        ];
        r.rows(&[set_fields(&hooked("%1", state, "s1"), &named)]);
        get(&list_panes().unwrap(), "%1").clone()
    };
    let row = |cmd: &str, state: &str| of(cmd, state, "101:5", "claude");
    tree("100", "101");
    let own = row("claude", "done");
    assert_eq!((own.state, own.said.as_str(), own.sess.as_str()), (State::Done, "ok", "s1"));
    tree("100", "102");
    let codex = row("codex", "done");
    assert_eq!((codex.state, codex.said.as_str(), codex.sess.as_str()), (State::Unknown, "", ""));
    let folder = std::path::Path::new(&codex.path).file_name().unwrap().to_str().unwrap();
    assert_eq!(codex.label(), folder, "codex has its folder's name");
    assert_eq!(row("node", "done").state, State::Unknown, "a codex from npm, as tmux names it");
    let waits = row("codex", "needs-input");
    assert_eq!(
        (waits.state, waits.msg.as_str(), waits.said.as_str()),
        (State::NeedsInput, "claude, stopped behind it: Claude needs your permission", "")
    );
    tree("100", "100");
    assert_eq!(row("bash", "done").state, State::Done, "the shell is in front");
    tree("102", "101");
    assert_eq!(of("wrap", "done", "101:5", "wrap").state, State::Done, "a wrapper runs that claude");
    let boxed = |cmd: &str, state: &str| of(cmd, state, "sandbox:1:7", "docker");
    let own = boxed("docker", "needs-input");
    assert_eq!(
        (own.state, own.ended, own.msg.as_str()),
        (State::NeedsInput, false, "Claude needs your permission")
    );
    assert_eq!(boxed("codex", "done").state, State::Unknown, "codex in front of a sandbox");
    assert_eq!(boxed("codex", "needs-input").state, State::NeedsInput, "whose claude still waits");
    tree("100", "102");
    r.rows(&[set_fields(
        &hooked("%2", "-", "-"),
        &[(Field::Cmd.i(), "codex"), (Field::AgentName.i(), "shop")],
    )]);
    assert_eq!(get(&list_panes().unwrap(), "%2").label(), "shop", "no claude was named there");
    std::fs::write(r.dir.join("ps"), "100 1 bash\n102 100 codex\n").unwrap();
    std::fs::remove_dir_all(r.dir.join("proc/101")).unwrap();
    assert_eq!(row("codex", "needs-input").state, State::Unknown, "that claude is gone");
    // a claude that quit leaves its session and no name
    r.rows(&[set_fields(&hooked("%1", "-", "s1"), &[(Field::Cmd.i(), "codex")])]);
    let quit = get(&list_panes().unwrap(), "%1").clone();
    assert_eq!((quit.state, quit.said.as_str(), quit.sess.as_str()), (State::Unknown, "", ""));
}

// ------------------------------------------- model and context on the card (#1330 A2)

/// A main-thread model call: `model`, its usage (input, cache_read, cache_creation,
/// output) and an end_turn text row.
fn usage_row(model: &str, u: [u64; 4]) -> String {
    let v = serde_json::json!({"type": "assistant", "timestamp": "2026-08-27T00:00:07.000Z",
        "message": {"model": model, "stop_reason": "end_turn", "content": [{"type": "text", "text": "ok"}],
        "usage": {"input_tokens": u[0], "cache_read_input_tokens": u[1],
            "cache_creation_input_tokens": u[2], "output_tokens": u[3]}}});
    format!("{v}\n")
}

/// The card's bottom border on a board `w` columns wide, for a done pane whose transcript is
/// `body` and whose `@panestate_rl` (Field::Allowance, #1600) is `rl`.
fn card_foot_at(tag: &str, body: &str, rl: &str, w: u16) -> String {
    let r = Rig::new(tag);
    r.transcript("s1", body);
    foot_of(&r, set_fields(&hooked("%1", "done", "s1"), &[(Field::Allowance.i(), rl)]), w)
}

/// `row` with its fields `at` set, padded with empty ones up to the highest (#1600, #1601).
fn set_fields(row: &str, at: &[(usize, &str)]) -> String {
    let mut f: Vec<&str> = row.split('\u{1f}').collect();
    for &(i, v) in at {
        if f.len() <= i {
            f.resize(i + 1, "");
        }
        f[i] = v;
    }
    f.join("\u{1f}")
}

/// The tile of `%1`, the rig's one row `row`, read through the fetch and drawn alone on a
/// board `w` columns wide.
fn drawn(r: &Rig, row: String, w: u16) -> ratatui::Terminal<ratatui::backend::TestBackend> {
    use cockpit_tui::board::{self, View};
    use cockpit_tui::theme::Theme;
    r.rows(&[row]);
    let ps = list_panes().unwrap();
    let one = [get(&ps, "%1").clone()];
    let th = Theme::fixed();
    let pvs = [Some(String::new())];
    let v = View {
        panes: &one,
        pvs: &pvs,
        th: &th,
        sel: 0,
        top: 0,
        clock: 0,
        note: None,
        help: None,
        go: None,
        stale: None,
        lost: false,
        never: false,
        cause: None,
        list: None,
        confirm: None,
        poll_err: "",
    };
    let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, 8)).unwrap();
    t.draw(|f| {
        board::render(f, f.area(), &v);
    })
    .unwrap();
    t
}

/// The part over the list, and each row with room for it, names the account that pays for the agent (#3408): its folder's, or the one that it is billed to.
/// One with a key of its own in main's folder, and one in a folder that is no account, never have a name that is wrong.
#[test]
fn the_list_names_each_agents_account() {
    use cockpit_tui::board::{self, Nav, View};
    let r = Rig::new("accounts");
    let home = r.dir.display().to_string();
    for d in [".claude", ".claude-2", "other"] {
        std::fs::create_dir_all(r.dir.join(d).join("projects")).unwrap();
        std::fs::write(r.dir.join(d).join("settings.json"), "{}").unwrap();
    }
    let second = format!("{home}/.claude-2");
    let other = format!("{home}/other");
    // two claudes that the hooks named, in front of their terminal and stopped behind what is
    for (pid, front) in [("4242", "4242"), ("4243", "9")] {
        std::fs::create_dir_all(r.dir.join("proc").join(pid)).unwrap();
        let stat = format!("{pid} (claude) S 1 {pid} {pid} 34816 {front} {}777 0", "0 ".repeat(13));
        std::fs::write(r.dir.join("proc").join(pid).join("stat"), stat).unwrap();
    }
    let (dir, mark, bill) = (Field::Cfg.i(), Field::CfgUnseen.i(), Field::Bill.i());
    let (named, state, started) = (Field::ClaudePid.i(), Field::State.i(), Field::Restarting.i());
    // the last four run where a claude on account 2 was: one started after it ended, one after it crashed, one while it is
    // stopped, and one that cockpit itself started there, whose folder has no hooks
    let agents = [
        ("first", vec![(dir, "")], "main"),
        ("second", vec![(dir, second.as_str())], "account 2"),
        ("moved", vec![(bill, "2")], "account 2"),
        ("ownkey", vec![(mark, "key")], "account ?"),
        ("elsewhere", vec![(dir, other.as_str())], "account ?"),
        ("after", vec![(dir, second.as_str()), (named, ""), (state, "-")], "account ?"),
        ("crash", vec![(dir, second.as_str()), (named, "0:7")], "account ?"),
        ("stopped", vec![(dir, second.as_str()), (named, "4243:777")], "account ?"),
        ("nohooks", vec![(dir, second.as_str()), (named, ""), (started, "1")], "account 2"),
    ];
    let rows = agents.iter().zip(1..).map(|((name, fields, _), n)| {
        let row = hooked(&format!("%{n}"), "running", &format!("3b0c5a52-0000-4000-8000-00000000000{n}"));
        let row = set_fields(&row, &[(Field::Name.i(), *name), (named, "4242:777")]);
        set_fields(&row, fields)
    });
    r.rows(&rows.collect::<Vec<_>>());
    let mut read = list_panes().unwrap();
    // the one with no state yet rests, and the list hides it until `d`
    read.iter_mut().for_each(|p| p.state = cockpit_tui::data::State::Running);
    let ps = board::arrange(&[], read, &mut None, 0);
    let th = cockpit_tui::theme::Theme::fixed();
    for w in [150, 97, 44] {
        for (name, _, account) in &agents {
            let sel = ps.iter().position(|p| p.name == *name).unwrap();
            let mut nav = Nav::new(ps[sel].id.clone());
            nav.settle(&ps, ratatui::layout::Rect::new(0, 0, w, 30));
            let v = View {
                panes: &ps,
                pvs: &[],
                th: &th,
                sel,
                top: 0,
                clock: 0,
                note: None,
                help: None,
                go: None,
                stale: None,
                lost: false,
                never: false,
                cause: None,
                list: Some(&nav),
                confirm: None,
                poll_err: "",
            };
            let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, 30)).unwrap();
            t.draw(|f| {
                board::render(f, f.area(), &v);
            })
            .unwrap();
            let screen = t.backend().to_string();
            let named: Vec<&str> = screen.lines().filter(|l| l.contains(name)).collect();
            // the part over the list first, and its row of the list last. A narrow row has no room for the account
            let (Some(over), Some(row)) = (named.first(), named.last()) else {
                panic!("{name} at {w}:\n{screen}")
            };
            let says = |l: &str| l.trim_matches('"').split("  ").any(|cell| cell.trim() == *account);
            assert!(says(over) && (w < 72 || says(row)), "{name}, {account}:\n{screen}");
        }
    }
}

/// [`drawn`]'s bottom border row.
fn foot_of(r: &Rig, row: String, w: u16) -> String {
    let t = drawn(r, row, w);
    let screen = t.backend().to_string();
    let rows: Vec<&str> = screen.lines().map(|l| l.trim_matches('"')).collect();
    rows.iter()
        .rev()
        .find(|l| l.starts_with(['└', '┗']))
        .unwrap_or_else(|| panic!("no bottom border:\n{screen}"))
        .to_string()
}

// ---------------------------------------------------- the allowance on the card (#1600)

const HOUR: i64 = 3600;
const DAY: i64 = 86400;

fn epoch_now() -> i64 {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
    i64::try_from(t.as_secs()).unwrap()
}

/// `@panestate_rl` as scripts/agent-context writes it, read `age` seconds ago: each
/// window's used share and its reset, in seconds from now; `None` is a window the payload
/// lacked.
fn rl(age: i64, five: Option<(u8, i64)>, week: Option<(u8, i64)>) -> String {
    let now = epoch_now();
    let w = |x: Option<(u8, i64)>| x.map_or("-_-".to_string(), |(u, r)| format!("{u}_{}", now + r));
    format!("{}_{}_{}", now - age, w(five), w(week))
}

/// The usage every allowance card draws with: `opus · 84k`.
fn opus_84k() -> String {
    usage_row("claude-opus-4-5", [10, 84_000, 0, 0])
}

/// 2h10m and 30 s of slack, so the countdown reads 2h10m however long the fetch takes.
const R5: i64 = 2 * HOUR + 10 * 60 + 30;

/// #1600: what is used of each window and the time to its reset show before the model and
/// the context.
#[test]
fn the_allowance_shows_before_the_model_and_context_on_the_card() {
    let foot = card_foot_at("rlmain", &opus_84k(), &rl(30, Some((42, R5)), Some((18, 3 * DAY + 2 * HOUR))), 80);
    let whole = " 5h 42% used, resets in 2h10m · 7d 18%, resets in 3d · opus · 84k ";
    assert!(foot.contains(whole), "{foot}");
}
