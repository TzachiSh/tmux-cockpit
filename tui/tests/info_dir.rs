//! #452: the info screen, `info --json` and the board name one work dir. Its own
//! binary: `gather` reads COCKPIT_TMUX, CLAUDE_CONFIG_DIR and HOME, process-global,
//! so every test here holds fake's environment lock.
mod fake;

use cockpit_tui::data::info::{Facts, GitRoot, cksum, gather, git_root};
use cockpit_tui::data::workdir::Source;
use cockpit_tui::data::{Field, list_panes};
use fake::EnvHeld;
use std::path::PathBuf;
/// A scratch tree under cargo's own scratch dir, removed on drop, so a failing
/// assert leaves nothing in the system temp dir.
struct Tmp(PathBuf);
impl Tmp {
    fn new(tag: &str) -> Tmp {
        let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("info-dir-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Tmp(d)
    }
    fn sub(&self, name: &str) -> String {
        let d = self.0.join(name);
        std::fs::create_dir_all(&d).unwrap();
        d.display().to_string()
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The board's slug: every byte outside `[A-Za-z0-9-]` is `-`.
fn slug(p: &str) -> String {
    p.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b == b'-' { b as char } else { '-' })
        .collect()
}

/// Pane %1 runs claude in `cwd`, `@cockpit_dir` is `opt`, and its transcript, where
/// both the board and info look, says `said`. The shim answers list-panes for the
/// board and display-message and show-option for info. Returns the shim's env.
fn rig(t: &Tmp, cwd: &str, opt: &str, said: &str) -> Vec<(&'static str, String)> {
    let d = &t.0;
    let home = d.join("home");
    let proj = home.join(".claude/projects").join(slug(cwd));
    std::fs::create_dir_all(&proj).unwrap();
    let tr = proj.join("s1.jsonl");
    std::fs::write(
        &tr,
        format!("{}\n", serde_json::json!({"type": "user", "cwd": said, "message": {}})),
    )
    .unwrap();
    let info = ["%1", "w:0 win", "claude", cwd, opt, "running", "", "", "", "s1", "", "1", ""];
    std::fs::write(d.join("display"), fake::info_row(&info)).unwrap();
    let board = fake::board_row_at(&[
        (Field::Id, "%1"),
        (Field::Wher, "w:0"),
        (Field::Name, "win"),
        (Field::Cmd, "claude"),
        (Field::State, "running"),
        (Field::Title, "-"),
        (Field::Msg, "-"),
        (Field::Sess, "s1"),
        (Field::Path, cwd),
        (Field::Pid, "100"),
        (Field::Review, "-"),
        (Field::Queued, "-"),
        (Field::Win, "@1"),
        (Field::Dir, opt),
    ]);
    std::fs::write(d.join("rows"), board + "\n").unwrap();
    let sh = format!(
        "{2}case \"$1\" in\nlist-panes) listed \"$@\" < '{0}/rows' ;;\n\
         display-message) case \"$5\" in *cockpit_tui_version*) cat '{0}/display' ;; *) cat '{0}/rows' ;; esac ;;\n\
         show-option) case \"$*\" in *@cockpit_transcript*) echo '{1}' ;; *) [ ! -e '{0}/unread' ] || exit 1; [ ! -e '{0}/unread1' ] || {{ rm '{0}/unread1'; exit 1; }}; echo '|claude|' ;; esac ;;\nesac\n",
        d.display(),
        tr.display(),
        fake::LISTED
    );
    fake::stub_tmux(&d.join("tmux"), &sh);
    vec![
        ("COCKPIT_TMUX", d.join("tmux").display().to_string()),
        // `set` never puts PATH back, so each rig adds an entry that outlives its folder
        ("PATH", fake::rig_path(&d.join("bin"))),
        ("CLAUDE_CONFIG_DIR", home.join(".claude").display().to_string()),
        ("HOME", home.display().to_string()),
        ("COCKPIT_READONLY", "1".into()),
    ]
}

fn set(g: &EnvHeld, t: &Tmp, env: &[(&'static str, String)]) {
    // the runner unset the caller's cache and state, which a lookup uses (#1066)
    fake::checked_state_held(g);
    for (k, v) in env {
        // SAFETY: every test in this binary holds the lock while it touches the environment.
        unsafe { fake::set_var(g, k, v) };
    }
    fake::assert_claude_is_the_rigs(&t.0);
}

fn facts(g: &EnvHeld, t: &Tmp, cwd: &str, opt: &str, said: &str) -> Facts {
    set(g, t, &rig(t, cwd, opt, said));
    gather("%1").unwrap()
}

/// `cockpit-tui info --json <pane>` under `env`: (exit code, stdout).
fn info_json(g: &EnvHeld, env: &[(&'static str, String)], pane: &str) -> (Option<i32>, Vec<u8>) {
    // the built binary starts here before any `set`: the same check first (#1066)
    fake::checked_state_held(g);
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["info", "--json", pane])
        .envs(env.iter().map(|(k, v)| (*k, v.as_str())))
        .output()
        .unwrap();
    (out.status.code(), out.stdout)
}

/// Rows: the transcript's cwd over the pane's; `@cockpit_dir` over both; a
/// dangling transcript cwd falls to the pane's. `root` follows the work dir (#500).
#[test]
fn the_work_dir_follows_the_board_order_and_root_follows_it() {
    let g = fake::env_lock();
    let t = Tmp::new("order");
    let (wt, opt, cwd) = (t.sub("wt"), t.sub("opt"), t.sub("cwd"));
    // wt its own repo, so a root off the cwd would be the checkout's, not wt
    let git = std::process::Command::new("git")
        .args(["init", "-q", &wt])
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .status();
    assert!(git.unwrap().success());
    let x = facts(&g, &t, &cwd, "", &wt);
    assert_eq!((x.work.as_str(), x.source), (wt.as_str(), Source::Session));
    // #500: root follows the work dir, as `prefix r` does once it reads `workdir`
    assert_eq!(Ok(GitRoot::Root(x.root.clone())), git_root(&wt), "root follows the work dir");
    assert_ne!(Ok(GitRoot::Root(x.root)), git_root(&cwd));
    let x = facts(&g, &t, &cwd, &opt, &wt);
    assert_eq!((x.work.as_str(), x.source), (opt.as_str(), Source::Declared));
    let x = facts(&g, &t, &cwd, "", "/no/such/wt");
    assert_eq!((x.work.as_str(), x.source), (cwd.as_str(), Source::PaneCwd));
}

/// The orchestrator's tmux-review will read `info --json %N`'s `dir`: the dir the
/// board's stat used for the same pane, for each of the three sources.
#[test]
fn info_json_dir_is_the_boards_work_dir() {
    let g = fake::env_lock();
    let t = Tmp::new("json");
    let (wt, opt, cwd) = (t.sub("wt"), t.sub("opt"), t.sub("cwd"));
    for (o, s, want) in [("", &wt, &wt), (opt.as_str(), &wt, &opt), ("", &"/no/such/wt".to_string(), &cwd)] {
        let env = rig(&t, &cwd, o, s);
        let (code, stdout) = info_json(&g, &env, "%1");
        let v: serde_json::Value = serde_json::from_slice(&stdout).unwrap_or_default();
        set(&g, &t, &env);
        let board = list_panes().unwrap().into_iter().find(|p| p.id == "%1").unwrap().dir;
        assert_eq!(
            (code, v["dir"].as_str(), board.as_str()),
            (Some(0), Some(want.as_str()), want.as_str())
        );
    }
}

/// "YYYY-MM-DDTHH:MM:SS.000Z" `ago` seconds before now, civil-from-days (Hinnant).
fn stamp(ago: i64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
    let t = now.as_secs() as i64 - ago;
    let (days, rem) = (t.div_euclid(86400), t.rem_euclid(86400));
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.000Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// #1355: `name` under the scratch tree, made a git repo, so a tool call into it names a tree.
fn repo(t: &Tmp, name: &str) -> String {
    let d = t.sub(name);
    let git = std::process::Command::new("git")
        .args(["init", "-q", &d])
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .status();
    assert!(git.unwrap().success());
    d
}

/// #1355: the rig's transcript gains a main-thread Bash call into `tree`, 30 s ago.
fn call_into(t: &Tmp, cwd: &str, tree: &str) {
    use std::io::Write;
    let tr = t.0.join("home/.claude/projects").join(slug(cwd)).join("s1.jsonl");
    let call = serde_json::json!({"type": "tool_use", "id": "u1", "name": "Bash",
        "input": {"command": format!("cd {tree} && make")}});
    let v = serde_json::json!({"type": "assistant", "timestamp": stamp(30), "cwd": cwd,
        "message": {"content": [call]}});
    let mut f = std::fs::OpenOptions::new().append(true).open(tr).unwrap();
    writeln!(f, "{v}").unwrap();
}

/// #1355: `@cockpit_cwd` is `hook` on the pane: the board's row's Field::Cwd, and field 16 of
/// info's own row, where info's format read it for a pane the board does not count before #2467.
/// The row keeps it there, so a format that read it again would show in the shell row below.
fn hook_cwd(t: &Tmp, hook: &str) {
    set_fields(t, "rows", &[(Field::Cwd.i(), hook)]);
    set_fields(t, "display", &[(16, hook)]);
}

/// The rig's `file` row, the board's `rows` or info's `display`, with each `(field, value)`
/// set: the row is a full one (#1374, #1396), and grows to hold a field past its end.
fn set_fields(t: &Tmp, file: &str, sets: &[(usize, &str)]) {
    let p = t.0.join(file);
    let row = std::fs::read_to_string(&p).unwrap();
    let mut f: Vec<&str> = row.trim_end_matches('\n').split('\u{1f}').collect();
    for &(i, v) in sets {
        if f.len() <= i {
            f.resize(i + 1, "");
        }
        f[i] = v;
    }
    std::fs::write(&p, f.join("\u{1f}") + "\n").unwrap();
}

/// #1355: the board's row is a shell's, not an agent's: no @panestate, a shell command and
/// a pid that is no process, so the agent test finds no tree either.
fn shell(t: &Tmp) {
    let p = t.0.join("rows");
    let row = std::fs::read_to_string(&p).unwrap();
    let mut f: Vec<&str> = row.trim_end_matches('\n').split('\u{1f}').collect();
    (f[Field::Cmd.i()], f[Field::State.i()], f[Field::Pid.i()]) = ("bash", "-", "999999999");
    std::fs::write(&p, f.join("\u{1f}") + "\n").unwrap();
}

/// #1355: a pane per source `workdir --source` names, on the rig: the rig's env.
fn case(t: &Tmp, src: &str) -> Vec<(&'static str, String)> {
    let (cwd, other) = (t.sub("cwd"), t.sub("other"));
    match src {
        "active-in" => {
            let env = rig(t, &cwd, "", &cwd);
            call_into(t, &cwd, &repo(t, "wt"));
            env
        }
        "session" => {
            let env = rig(t, &cwd, "", "/no/such/wt");
            hook_cwd(t, &other);
            env
        }
        "declared" => rig(t, &cwd, &other, &cwd),
        _ => rig(t, &cwd, "", "/no/such/wt"),
    }
}

/// `cockpit-tui workdir --source <pane>` under `env`: the dir and the source, split at the
/// last tab as docs/board.md says.
fn source(g: &EnvHeld, env: &[(&'static str, String)], pane: &str) -> (String, String) {
    fake::checked_state_held(g);
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["workdir", "--source", pane])
        .envs(env.iter().map(|(k, v)| (*k, v.as_str())))
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&out.stdout).trim_end_matches('\n').to_string();
    let (d, src) = s.rsplit_once('\t').unwrap_or_default();
    (d.to_string(), src.to_string())
}

/// #1355: the agent's fresh `cd` into a tree outranks the transcript's cwd on the info
/// screen, as on the board.
#[test]
fn an_active_in_tree_is_the_info_work_dir() {
    let g = fake::env_lock();
    let t = Tmp::new("activein");
    let (cwd, wt) = (t.sub("cwd"), repo(&t, "wt"));
    let env = rig(&t, &cwd, "", &cwd);
    call_into(&t, &cwd, &wt);
    set(&g, &t, &env);
    assert_eq!(gather("%1").unwrap().work, wt);
}

/// #1355: with no `@cockpit_dir`, the hooks' `@cockpit_cwd` is the info work dir, before
/// the pane's launch dir.
#[test]
fn a_cockpit_cwd_alone_is_the_info_work_dir() {
    let g = fake::env_lock();
    let t = Tmp::new("hookcwd");
    let (cwd, hook) = (t.sub("cwd"), t.sub("hook"));
    let env = rig(&t, &cwd, "", "/no/such/wt");
    hook_cwd(&t, &hook);
    set(&g, &t, &env);
    assert_eq!(gather("%1").unwrap().work, hook);
}

/// #1355: a shell pane on the rig whose `@cockpit_dir` and `@cockpit_cwd` are folders named
/// `opt` and `hook`, "" for unset: its facts, and the folder that should win.
fn shell_pane(g: &EnvHeld, name: &str, opt: &str, hook: &str) -> (Facts, String) {
    let t = Tmp::new(&format!("shell-{name}"));
    let cwd = t.sub("cwd");
    let at = |n: &str| if n.is_empty() { String::new() } else { t.sub(n) };
    let (opt, hook) = (at(opt), at(hook));
    let env = rig(&t, &cwd, &opt, "");
    if !hook.is_empty() {
        hook_cwd(&t, &hook);
    }
    shell(&t);
    set(g, &t, &env);
    let want = [opt, cwd].into_iter().find(|d| !d.is_empty()).unwrap();
    (gather("%1").unwrap(), want)
}

/// #1355: a shell pane has no transcript: its folder is `@cockpit_dir`, else its cwd, the one
/// rule every reader takes (#2467). `@cockpit_cwd` is a claude's hook cwd, stale once that claude
/// is gone, so it is never the folder here. Rows: the dir alone, the cwd option alone, no option.
#[test]
fn a_shell_panes_work_dir_is_its_options_else_its_cwd() {
    let g = fake::env_lock();
    let rows = [
        ("dir", "opt", "", Source::Declared),
        ("hook", "", "hook", Source::PaneCwd),
        ("none", "", "", Source::PaneCwd),
    ];
    for (name, opt, hook, src) in rows {
        let (x, want) = shell_pane(&g, name, opt, hook);
        assert_eq!((x.agent, x.work, x.source), (false, want, src), "{name}");
    }
}

/// #1355: the screen's work row is `<dir>  (<source>)`, the pair `workdir --source` prints
/// for the same pane. Rows: one per source.
#[test]
fn the_screens_dir_row_is_what_workdir_source_answers() {
    let g = fake::env_lock();
    for src in ["active-in", "session", "declared", "pane-cwd"] {
        let t = Tmp::new(&format!("row-{src}"));
        let env = case(&t, src);
        let (d, s) = source(&g, &env, "%1");
        set(&g, &t, &env);
        let glyphs = &cockpit_tui::theme::Theme::fixed().g;
        let r = cockpit_tui::info::rows(&gather("%1").unwrap(), glyphs, 400);
        let want = ("dir".to_string(), format!("{d}  ({s})"));
        assert_eq!((s.as_str(), r.contains(&want)), (src, true), "{src}: {r:?}");
    }
}

/// #1355: `info --json`'s `source` is the one `workdir --source` prints, next to the same
/// `dir`. Rows: one per source.
#[test]
fn info_json_source_is_what_workdir_source_answers() {
    let g = fake::env_lock();
    for src in ["active-in", "session", "declared", "pane-cwd"] {
        let t = Tmp::new(&format!("json-{src}"));
        let env = case(&t, src);
        let (d, s) = source(&g, &env, "%1");
        let (code, stdout) = info_json(&g, &env, "%1");
        let v: serde_json::Value = serde_json::from_slice(&stdout).unwrap_or_default();
        let got = (code, v["dir"].as_str(), v["source"].as_str());
        assert_eq!((s.as_str(), got), (src, (Some(0), Some(d.as_str()), Some(src))), "{src}");
    }
}

/// A pane that is not there: exit 1, nothing on stdout, as `--text` does.
#[test]
fn info_json_for_no_such_pane_is_exit_1_and_silent() {
    let g = fake::env_lock();
    let t = Tmp::new("gone");
    let env = rig(&t, &t.sub("cwd"), "", "");
    std::fs::write(t.0.join("display"), "").unwrap();
    assert_eq!(info_json(&g, &env, "%9"), (Some(1), vec![]));
}

/// #2467: while tmux does not answer the read of the agent list, a pane the board's test takes
/// for no agent's may run one the list would name, so its folder is not known: gather says why and
/// `info --json` exits 1 with nothing on stdout. A pane marked with @panestate is an agent's
/// without the list, so its folder stands. Before, the unmarked pane got the plain folder.
#[test]
fn with_the_agent_list_unread_an_unmarked_panes_folder_is_not_known() {
    let g = fake::env_lock();
    let t = Tmp::new("unread-shell");
    let env = rig(&t, &t.sub("cwd"), "", "");
    shell(&t);
    std::fs::write(t.0.join("unread"), "").unwrap();
    set(&g, &t, &env);
    let why = format!("{}, so the folder of %1 is not known", cockpit_tui::data::AGENTS_UNREAD);
    assert_eq!(gather("%1").map(|x| x.work), Err(why));
    assert_eq!(info_json(&g, &env, "%1"), (Some(1), vec![]));
    let t = Tmp::new("unread-marked");
    let (cwd, opt) = (t.sub("cwd"), t.sub("opt"));
    let env = rig(&t, &cwd, &opt, "");
    std::fs::write(t.0.join("unread"), "").unwrap();
    set(&g, &t, &env);
    let x = gather("%1").unwrap();
    assert_eq!((x.agent, x.work), (true, opt), "a marked pane keeps its folder");
}

/// #2467: gather reads the row and checks the agent list in one pass, so when only the first read
/// of the list goes unanswered, the check takes that no answer and the unmarked pane's folder is
/// not known. A check of its own would ask again and get the list.
#[test]
fn one_unanswered_read_of_the_agent_list_holds_for_gathers_folder() {
    let g = fake::env_lock();
    let t = Tmp::new("unread-once");
    let env = rig(&t, &t.sub("cwd"), "", "");
    shell(&t);
    std::fs::write(t.0.join("unread1"), "").unwrap();
    set(&g, &t, &env);
    let why = format!("{}, so the folder of %1 is not known", cockpit_tui::data::AGENTS_UNREAD);
    assert_eq!(gather("%1").map(|x| x.work), Err(why));
}

/// #2467: a row tmux cut short of FIELDS, which still names the pane, is a read tmux did not answer
/// whole, as `workdir` takes it (exit 3): gather says so, and names no folder off the cut row.
#[test]
fn a_pane_row_cut_short_leaves_gathers_folder_unknown() {
    let g = fake::env_lock();
    let t = Tmp::new("short-row");
    let env = rig(&t, &t.sub("cwd"), "", "");
    std::fs::write(t.0.join("rows"), "%1\u{1f}w:0\u{1f}win\n").unwrap();
    set(&g, &t, &env);
    // written out: a board before #2467 has no ROW_UNREAD, and the row must build there to fail
    let why = "tmux did not answer the read of the pane, so the folder of %1 is not known".to_string();
    assert_eq!(gather("%1").map(|x| x.work), Err(why));
}

/// #460: gather reads `@cockpit_job_name` and `@cockpit_job`, the name cleaned
/// (a pane title); with neither, no job.
#[test]
fn gather_reads_the_bound_job_cleaned() {
    let g = fake::env_lock();
    let t = Tmp::new("job");
    let cwd = t.sub("cwd");
    set(&g, &t, &rig(&t, &cwd, "", ""));
    set_fields(&t, "display", &[(13, "bg_7"), (14, "swe\u{202e}ep\u{7}")]);
    assert_eq!(gather("%1").unwrap().job, Some(("sweep".to_string(), "bg_7".to_string())));
    set_fields(&t, "display", &[(13, ""), (14, "")]);
    assert_eq!(gather("%1").unwrap().job, None);
    // a name with no id is no bind (the poller sets both at once): never `(@cockpit_job )`
    set_fields(&t, "display", &[(13, ""), (14, "lone")]);
    assert_eq!(gather("%1").unwrap().job, None);
}

/// #1887: gather cleans each field by `pick::clean`, as it cleans the bound job's name: the
/// message, the queued buffer and the title lose a bidi character, U+2028 and U+2029 as they lose a
/// control character.
#[test]
fn gather_cleans_its_fields_by_pick_clean() {
    let g = fake::env_lock();
    let t = Tmp::new("clean");
    let cwd = t.sub("cwd");
    set(&g, &t, &rig(&t, &cwd, "", ""));
    let bad = "a\u{202e}b\u{2028}c\u{2029}d\u{7}";
    set_fields(&t, "display", &[(6, bad), (8, bad), (10, bad)]);
    let x = gather("%1").unwrap();
    assert_eq!((x.msg.as_str(), x.queued.as_str(), x.title.as_str()), ("abcd", "abcd", "abcd"));
}

/// #448: a viewer pane bound to a background job has no @cockpit_session or
/// @cockpit_transcript; info finds the job's transcript, under the job's own project
/// dir, by @cockpit_job_session, as the board does, and works in its cwd.
#[test]
fn a_bound_viewer_reads_its_jobs_transcript_by_the_job_session() {
    let g = fake::env_lock();
    let t = Tmp::new("jobsess");
    let (wt, cwd) = (t.sub("wt"), t.sub("cwd"));
    let env = rig(&t, &cwd, "", &wt);
    let projects = t.0.join("home/.claude/projects");
    std::fs::create_dir_all(projects.join("-job")).unwrap();
    let from = projects.join(slug(&cwd)).join("s1.jsonl");
    std::fs::rename(from, projects.join("-job/sjob.jsonl")).unwrap();
    // #448: the board's row as tmux expands it: no @cockpit_session (Field::Sess), the job's
    // (Field::JobSess)
    set_fields(&t, "rows", &[(Field::Sess.i(), "-"), (Field::JobSess.i(), "sjob")]);
    let d = t.0.display();
    let sh = format!(
        "{listed}case \"$1\" in\nlist-panes) listed \"$@\" < '{d}/rows' ;;\n\
         display-message) case \"$5\" in *cockpit_tui_version*) cat '{d}/display' ;; \
         *) cat '{d}/rows' ;; esac ;;\n\
         show-option) case \"$*\" in *@cockpit_job_session*) echo sjob ;; \
         *@cockpit_agents_glob*) echo '|claude|' ;; esac ;;\nesac\n",
        listed = fake::LISTED
    );
    fake::stub_tmux(&t.0.join("tmux"), &sh);
    set(&g, &t, &env);
    let x = gather("%1").unwrap();
    assert_eq!((x.work.as_str(), x.source), (wt.as_str(), Source::Session));
}

/// #1267: the rig's fake tmux, answering @cockpit_session with `own` and
/// @cockpit_job_session with `job`, and no @cockpit_transcript.
fn session_shim(t: &Tmp, own: &str, job: &str) {
    let d = t.0.display();
    let sh = format!(
        "{listed}case \"$1\" in\nlist-panes) listed \"$@\" < '{d}/rows' ;;\n\
         display-message) case \"$5\" in *cockpit_tui_version*) cat '{d}/display' ;; \
         *) cat '{d}/rows' ;; esac ;;\n\
         show-option) case \"$*\" in *@cockpit_job_session*) echo '{job}' ;; \
         *@cockpit_session*) echo '{own}' ;; \
         *@cockpit_agents_glob*) echo '|claude|' ;; esac ;;\nesac\n",
        listed = fake::LISTED
    );
    fake::stub_tmux(&t.0.join("tmux"), &sh);
}

/// #1267: a pane sent to the background keeps its own @cockpit_session and gains
/// its job's; info reads the pane's own transcript first, as the board does.
#[test]
fn the_panes_own_session_outranks_the_job_session_on_the_info_screen() {
    let g = fake::env_lock();
    let t = Tmp::new("ownrank");
    let (own, job, cwd) = (t.sub("own"), t.sub("job"), t.sub("cwd"));
    let env = rig(&t, &cwd, "", &own);
    let projects = t.0.join("home/.claude/projects");
    std::fs::create_dir_all(projects.join("-job")).unwrap();
    let row = serde_json::json!({"type": "user", "cwd": job, "message": {}});
    std::fs::write(projects.join("-job/sjob.jsonl"), format!("{row}\n")).unwrap();
    session_shim(&t, "s1", "sjob");
    set(&g, &t, &env);
    assert_eq!(gather("%1").unwrap().work, own);
}

/// #1267: the info screen's session is the one its transcript came from, as
/// `--json`'s is: the pane's own, else its bound job's. Rows: own, job only.
#[test]
fn the_info_session_is_the_panes_own_else_its_jobs() {
    let g = fake::env_lock();
    let t = Tmp::new("infosid");
    let cwd = t.sub("cwd");
    set(&g, &t, &rig(&t, &cwd, "", ""));
    let plain = std::fs::read_to_string(t.0.join("display")).unwrap();
    let mut f: Vec<&str> = plain.split('\u{1f}').collect();
    f[13..16].copy_from_slice(&["bg_7", "alpha", "sjob"]);
    std::fs::write(t.0.join("display"), f.join("\u{1f}")).unwrap();
    let own = gather("%1").unwrap().sid;
    f[9] = "";
    std::fs::write(t.0.join("display"), f.join("\u{1f}")).unwrap();
    assert_eq!((own, gather("%1").unwrap().sid), ("s1".to_string(), "sjob".to_string()));
}

/// #1066: started by hand with a caller's XDG_CACHE_HOME kept, this binary's rig
/// refuses before a lookup can read or write the agents cache there.
#[test]
fn a_kept_agents_cache_is_refused() {
    let kept = [("XDG_CACHE_HOME", "/canary-1066/cache")];
    let (code, said) = fake::run_by_hand("the_work_dir_follows_the_board_order_and_root_follows_it", &kept);
    let refused = said.contains("the caller's state refused (#1066): XDG_CACHE_HOME set. ");
    assert_eq!((code, refused), (Some(101), true), "{said}");
}

/// #1066: started by hand with a caller's XDG_STATE_HOME kept, this binary's rig
/// refuses before it can read the review folder there.
#[test]
fn a_kept_state_folder_is_refused() {
    let kept = [("XDG_STATE_HOME", "/canary-1066/state")];
    let (code, said) = fake::run_by_hand("the_work_dir_follows_the_board_order_and_root_follows_it", &kept);
    let refused = said.contains("the caller's state refused (#1066): XDG_STATE_HOME set. ");
    assert_eq!((code, refused), (Some(101), true), "{said}");
}

/// #1066: `info_json` starts the built binary with the rig's HOME before any `set`, so it
/// checks too: started by hand with a caller's XDG_CACHE_HOME kept, that row is refused.
#[test]
fn a_kept_cache_is_refused_before_the_built_binary_starts() {
    let kept = [("XDG_CACHE_HOME", "/canary-1066/cache")];
    let (code, said) = fake::run_by_hand("info_json_for_no_such_pane_is_exit_1_and_silent", &kept);
    let refused = said.contains("the caller's state refused (#1066): XDG_CACHE_HOME set. ");
    assert_eq!((code, refused), (Some(101), true), "{said}");
}

/// #1396: tmux prints every field of info's own format for a pane that is there, so a row
/// one field short of it is no such pane.
#[test]
fn an_info_row_one_field_short_is_no_such_pane() {
    let g = fake::env_lock();
    let t = Tmp::new("short");
    set(&g, &t, &rig(&t, &t.sub("cwd"), "", ""));
    let whole = std::fs::read_to_string(t.0.join("display")).unwrap();
    let short = whole.rsplit_once('\u{1f}').unwrap().0;
    std::fs::write(t.0.join("display"), short).unwrap();
    assert_eq!(gather("%1"), Err("no such pane %1".to_string()));
}

/// #1407: the info title names the pane by its label, `session:window · name`, never its id,
/// which the first row keeps. A shell the board does not count, the pid one no process holds, is
/// named by its window as its tab names it (#2116), never by Field::AgentName, the name an
/// agent's label shows.
#[test]
fn the_info_title_names_the_pane_by_its_label() {
    use cockpit_tui::{info, theme::Theme};
    use ratatui::{Terminal, backend::TestBackend};
    let g = fake::env_lock();
    let t = Tmp::new("label");
    let cwd = t.sub("cwd");
    set(&g, &t, &rig(&t, &cwd, "", ""));
    let c = cwd.as_str();
    let shell = ["%1", "w:0 win", "bash", c, "", "", "", "", "", "", "", "1", ""];
    std::fs::write(t.0.join("display"), fake::info_row(&shell)).unwrap();
    let row = fake::board_row_at(&[
        (Field::Id, "%1"),
        (Field::Wher, "w:0"),
        (Field::Name, "win"),
        (Field::Cmd, "bash"),
        (Field::State, "-"),
        (Field::Title, "-"),
        (Field::Msg, "-"),
        (Field::Sess, "-"),
        (Field::Path, c),
        (Field::Pid, "4194305"),
        (Field::Review, "-"),
        (Field::Queued, "-"),
        (Field::Win, "@1"),
        (Field::AgentName, "zz-folder"),
    ]);
    std::fs::write(t.0.join("rows"), row + "\n").unwrap();
    let s = info::Screen::of(gather("%1"));
    let mut term = Terminal::new(TestBackend::new(60, 12)).unwrap();
    term.draw(|f| info::render(f, f.area(), &Theme::fixed(), &s)).unwrap();
    let top = term.backend().to_string().lines().next().unwrap_or_default().to_string();
    assert!(top.contains(" info · w:0 · win "), "{top}");
    assert!(!top.contains("%1") && !top.contains("zz-folder"), "{top}");
}

/// #1588: the review dir is under the state folder by `store::xdg_dir`, where tmux-review
/// keeps it: a relative XDG_STATE_HOME is ignored, so the one under HOME's .local/state shows.
#[test]
fn a_relative_xdg_state_home_is_ignored_for_the_review_dir() {
    let g = fake::env_lock();
    let t = Tmp::new("xdgrel");
    let (wt, cwd) = (t.sub("wt"), t.sub("cwd"));
    let mut env = rig(&t, &cwd, "", &wt);
    let key = format!("1-{}", cksum(git_root(&wt).unwrap().shown(&wt).unwrap().as_bytes()));
    let sess = t.0.join("home/.local/state/tmux-cockpit/review").join(key);
    std::fs::create_dir_all(&sess).unwrap();
    env.push(("XDG_STATE_HOME", "rel".into()));
    fake::checked_state_held(&g);
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["info", "--text", "%1"])
        .envs(env.iter().map(|(k, v)| (*k, v.as_str())))
        .current_dir(&cwd)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains(&format!("review dir {}", sess.display())), "{text}");
}

/// A one-commit repo on main in `t`'s folder `r`: its path.
fn one_commit_repo(t: &Tmp) -> String {
    let d = t.sub("r");
    let git = |args: &[&str]| {
        let o = std::process::Command::new("git")
            .args(["-C", d.as_str()])
            .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .status();
        assert!(o.unwrap().success(), "git {args:?}");
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["commit", "-q", "--allow-empty", "-m", "one"]);
    d
}

/// A git in `t`'s `bin`, first on the rig's PATH, that runs the shell line `on` for each of
/// its arguments `$a`, then the real git.
fn stand_in(t: &Tmp, on: &str) {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let real = std::env::split_paths(&path).map(|p| p.join("git")).find(|p| p.is_file());
    let real = real.expect("a git on PATH");
    let body = format!("#!/bin/sh\nfor a; do {on}; done\nexec '{}' \"$@\"\n", real.display());
    let bin = t.0.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    fake::write_exec(&bin.join("git"), &body);
}

/// #2698: [`stand_in`]'s git is written by a `cp` child (`fake::write_exec`) and renamed in,
/// so this process never opens the file that runs for writing. A fork on any other thread holds
/// a copy of each fd this process has open until it execs, a writer on the script among them,
/// and a run of the script is then ETXTBSY. That race cannot be held, so the row reads its
/// cause: a file already at the path is linked from elsewhere, and its bytes stay as they were,
/// so the stand-in was put in place as a new file, not written into the one there.
#[test]
fn a_stand_in_git_is_put_in_place_not_written_into() {
    let _g = fake::env_lock();
    let t = Tmp::new("stand-in-new");
    let old = t.0.join("old");
    std::fs::write(&old, "old\n").unwrap();
    std::fs::create_dir_all(t.0.join("bin")).unwrap();
    std::fs::hard_link(&old, t.0.join("bin/git")).unwrap();
    stand_in(&t, "true");
    assert_eq!(std::fs::read_to_string(&old).unwrap(), "old\n", "written in place");
    let git = std::fs::read_to_string(t.0.join("bin/git")).unwrap();
    assert!(git.starts_with("#!/bin/sh\nfor a; do true; done\n"), "{git}");
}

/// #2367: info's `root` and `base` rows for a pane in a one-commit repo, under a git that
/// sleeps `secs` before any call naming `word`, and how long the read took.
fn rows_under_nap(g: &EnvHeld, tag: &str, word: &str, secs: &str) -> (Vec<(String, String)>, std::time::Duration) {
    let t = Tmp::new(tag);
    let d = one_commit_repo(&t);
    let env = rig(&t, &d, "", &d);
    stand_in(&t, &format!("[ \"$a\" = {word} ] && sleep {secs}"));
    set(g, &t, &env);
    let glyphs = &cockpit_tui::theme::Theme::fixed().g;
    let start = std::time::Instant::now();
    let x = gather("%1").unwrap();
    let took = start.elapsed();
    let r = cockpit_tui::info::rows(&x, glyphs, 400);
    fake::checked_state_held(g);
    (r.into_iter().filter(|(k, _)| k == "root" || k == "base").collect(), took)
}

/// #2367: a HEAD read that does not answer in 2 s shows in the base row as a timeout, not
/// as a base and not as a failed read.
#[test]
fn a_head_read_past_its_wait_shows_git_timed_out_in_the_base_row() {
    let g = fake::env_lock();
    let (rows, took) = rows_under_nap(&g, "naphead", "--verify", "5");
    let base: Vec<&str> = rows.iter().filter(|(k, _)| *k == "base").map(|(_, v)| v.as_str()).collect();
    assert_eq!(base, ["git timed out after 2 s"], "after {took:?}");
    assert!(took < std::time::Duration::from_secs(4), "it took {took:?}");
}

/// #2367: a root read that does not answer in 2 s shows in the root row as a timeout, never
/// as the work dir itself, and nothing past it is read: no base row.
#[test]
fn a_root_read_past_its_wait_shows_git_timed_out_in_the_root_row() {
    let g = fake::env_lock();
    let (rows, took) = rows_under_nap(&g, "naproot", "--show-toplevel", "5");
    assert_eq!(
        rows,
        [("root".to_string(), "git timed out after 2 s".to_string())],
        "after {took:?}"
    );
    assert!(took < std::time::Duration::from_secs(4), "it took {took:?}");
}

/// #2367: the review base's reads together past 20 s show in the base row as a timeout.
#[test]
fn a_base_read_past_its_wait_shows_git_timed_out_in_the_base_row() {
    let g = fake::env_lock();
    let (rows, took) = rows_under_nap(&g, "napbase", "for-each-ref", "30");
    let base: Vec<&str> = rows.iter().filter(|(k, _)| *k == "base").map(|(_, v)| v.as_str()).collect();
    assert_eq!(base, ["git timed out after 20 s"], "after {took:?}");
    assert!(took < std::time::Duration::from_secs(25), "it took {took:?}");
}

/// #2277: info's base rows for a pane in a one-commit repo, with a git first on
/// PATH that exits `code` from rev-parse --verify and logs that call (none: no
/// stand-in): the screen's base rows and the logged calls.
fn base_under_verify(g: &EnvHeld, tag: &str, code: Option<u8>) -> (Vec<String>, Vec<String>) {
    let (base, _, hits) = base_and_text_under_verify(g, tag, code);
    (base, hits)
}

/// [`base_under_verify`], and `info --text %1`'s `base` lines from the built binary
/// under the same rig.
fn base_and_text_under_verify(g: &EnvHeld, tag: &str, code: Option<u8>) -> (Vec<String>, Vec<String>, Vec<String>) {
    let t = Tmp::new(tag);
    let d = one_commit_repo(&t);
    let hit = t.0.join("hit");
    let env = rig(&t, &d, "", &d);
    if let Some(code) = code {
        let on = format!(
            "[ \"$a\" = --verify ] && {{ printf '%s\\n' \"$*\" >> '{}'; exit {code}; }}",
            hit.display()
        );
        stand_in(&t, &on);
    }
    set(g, &t, &env);
    let glyphs = &cockpit_tui::theme::Theme::fixed().g;
    let r = cockpit_tui::info::rows(&gather("%1").unwrap(), glyphs, 400);
    let base = r.into_iter().filter(|(k, _)| k == "base").map(|(_, v)| v).collect();
    let log = std::fs::read_to_string(&hit).unwrap_or_default();
    let hits: Vec<String> = log.lines().map(String::from).collect();
    let _ = std::fs::remove_file(&hit);
    fake::checked_state_held(g);
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .args(["info", "--text", "%1"])
        .envs(env.iter().map(|(k, v)| (*k, v.as_str())))
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| l.starts_with("base "))
        .map(String::from)
        .collect();
    (base, text, hits)
}

/// The one logged call is info's read of HEAD.
fn read_head_once(hits: &[String]) {
    let ok = hits.len() == 1 && hits[0].contains("rev-parse") && hits[0].ends_with(" HEAD");
    assert!(ok, "the stand-in hit {hits:?}");
}

/// #2277: git failing to read HEAD (exit 128) shows in the base row, never as
/// a repo with no commit, in the words of a failed base read (#2572).
#[test]
fn a_head_git_fails_to_read_shows_in_the_base_row() {
    let g = fake::env_lock();
    let (base, hits) = base_under_verify(&g, "verify128", Some(128));
    assert_eq!(base, ["git could not read the review base"]);
    read_head_once(&hits);
}

/// #2277: `info --text` prints the same failed base row, where tests/run.sh reads it.
#[test]
fn a_head_git_fails_to_read_shows_in_info_text() {
    let g = fake::env_lock();
    let (_, text, _) = base_and_text_under_verify(&g, "verify128text", Some(128));
    assert!(
        text.len() == 1 && text[0].ends_with("git could not read the review base"),
        "{text:?}"
    );
}

/// #2277, a green control: rev-parse --verify exiting 1 is a repo with no commit
/// yet, which has no base row.
#[test]
fn a_head_read_that_exits_1_has_no_base_row() {
    let g = fake::env_lock();
    let (base, hits) = base_under_verify(&g, "verify1", Some(1));
    assert_eq!(base, Vec::<String>::new());
    read_head_once(&hits);
}

/// #2277, a green control: a repo with a commit has its base row.
#[test]
fn a_repo_with_a_commit_has_its_base_row() {
    let g = fake::env_lock();
    let (base, hits) = base_under_verify(&g, "verify0", None);
    assert!(base.len() == 1 && !base[0].starts_with("git:"), "{base:?}");
    assert_eq!(hits, Vec::<String>::new());
}
