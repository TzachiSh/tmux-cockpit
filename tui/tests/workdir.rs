//! #500: `cockpit-tui workdir %N` prints the board's `Pane.dir` for one pane, and
//! never asks `claude agents`. Both binaries run under one shimmed tmux, so the
//! board's `--json` and `workdir` read the same fixture.
mod fake;

use cockpit_tui::data::Field;

use std::path::{Path, PathBuf};
use std::process::Command;

/// A scratch tree under cargo's own scratch dir, removed on drop.
struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn exec(p: &Path, body: &str) {
    fake::write_exec(p, body);
}

/// The board's FIELDS row: id, cmd, @panestate, @cockpit_session, cwd, pid, @cockpit_dir.
fn row(id: &str, cmd: &str, state: &str, sess: &str, cwd: &str, pid: &str, opt: &str) -> String {
    fake::board_row_at(&[
        (Field::Id, id),
        (Field::Wher, "w:0"),
        (Field::Name, "win"),
        (Field::Cmd, cmd),
        (Field::State, state),
        (Field::Title, "-"),
        (Field::Msg, "-"),
        (Field::Sess, sess),
        (Field::Path, cwd),
        (Field::Pid, pid),
        (Field::Review, "-"),
        (Field::Queued, "-"),
        (Field::Win, "@1"),
        (Field::Dir, opt),
    ])
}

struct Rig {
    t: Tmp,
    env: Vec<(&'static str, String)>,
}

impl Rig {
    fn new(tag: &str) -> Rig {
        let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("workdir-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("bin")).unwrap();
        let s = d.display();
        // display-message answers for the -t pane only, as tmux does; nothing for a missing one.
        // STUB_READ_FAIL fails every display-message, as a tmux that cannot answer does, and
        // STUB_LIST_FAIL the read of the agent list (#2467).
        fake::stub_tmux(
            &d.join("bin/tmux"),
            &format!(
                "{listed}us=$(printf '\\037')\n\
                 case \"$1\" in\n\
                 list-panes) listed \"$@\" < '{s}/rows' ;;\n\
                 display-message) [ -z \"$STUB_READ_FAIL\" ] || exit 1\n\
                   grep -a \"^$4$us\" '{s}/rows' || printf '\\037%.0s' $(seq 15) ;;\n\
                 show-option) [ -z \"$STUB_LIST_FAIL\" ] || exit 1; printf '|claude|codex|' ;;\n\
                 esac\n",
                listed = fake::LISTED
            ),
        );
        exec(&d.join("bin/ps"), &format!("#!/bin/sh\necho 1 >> '{s}/ps-calls'\ncat '{s}/ps'\n"));
        exec(
            &d.join("bin/claude"),
            &format!("#!/bin/sh\necho \"$*\" >> '{s}/claude-calls'\nprintf '[]'\n"),
        );
        exec(&d.join("bin/git"), "#!/bin/sh\nexit 1\n");
        std::fs::write(d.join("ps"), "").unwrap();
        let env = vec![
            ("PATH", format!("{s}/bin:{}", std::env::var("PATH").unwrap_or_default())),
            ("COCKPIT_TMUX", format!("{s}/bin/tmux")),
            ("HOME", s.to_string()),
            ("CLAUDE_CONFIG_DIR", format!("{s}/.claude")),
            ("COCKPIT_READONLY", "1".into()),
            // #505: no proc under it, so the walk asks the fake ps, not a live pid of the same number
            ("COCKPIT_PROC_DIR", format!("{s}/proc")),
            ("XDG_STATE_HOME", format!("{s}/state")),
        ];
        Rig { t: Tmp(d), env }
    }

    fn dir(&self, name: &str) -> String {
        let d = self.t.0.join(name);
        std::fs::create_dir_all(&d).unwrap();
        d.display().to_string()
    }

    /// The session's transcript under the cwd's project slug, saying `cwd`.
    fn transcript(&self, launch: &str, sess: &str, cwd: &str) {
        let slug: String = launch
            .bytes()
            .map(|b| if b.is_ascii_alphanumeric() || b == b'-' { b as char } else { '-' })
            .collect();
        let p = self.t.0.join(".claude/projects").join(slug);
        std::fs::create_dir_all(&p).unwrap();
        let v = serde_json::json!({"type": "user", "timestamp": "2026-08-27T00:00:00.000Z", "cwd": cwd, "message": {"content": "go"}});
        std::fs::write(p.join(format!("{sess}.jsonl")), format!("{v}\n")).unwrap();
    }

    fn run(&self, args: &[&str]) -> (Option<i32>, String) {
        let o = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
            .args(args)
            .envs(self.env.iter().map(|(k, v)| (*k, v.as_str())))
            // the caller's log is not the rig's: a lookup writes a line to it (#1066)
            .env_remove("COCKPIT_LOG")
            // HOME is the rig's, and so must be the agents cache under it (data/agents.rs:162)
            .env_remove("XDG_CACHE_HOME")
            .output()
            .unwrap();
        (o.status.code(), String::from_utf8_lossy(&o.stdout).into_owned())
    }

    fn claude_calls(&self) -> String {
        std::fs::read_to_string(self.t.0.join("claude-calls")).unwrap_or_default()
    }
}

/// The board's `--json` `dir` for `id`.
fn board_dir(r: &Rig, id: &str) -> String {
    let (code, out) = r.run(&["--json"]);
    assert_eq!(code, Some(0));
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let row = v
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["id"] == id)
        .unwrap_or_else(|| panic!("{id} not on the board"));
    row["dir"].as_str().unwrap().to_string()
}

/// Rows: a version-named claude whose transcript moved it, a pane with
/// `@cockpit_dir`, a transcript-only pane, one whose transcript is missing, and
/// one with no session at all. `workdir` prints what the board's `dir` says.
#[test]
fn workdir_is_the_boards_dir_for_every_kind_of_pane() {
    let r = Rig::new("agree");
    let (launch, wt, opt, gone) = (r.dir("main"), r.dir("wt"), r.dir("opt"), r.dir("gone-sess"));
    r.transcript(&launch, "s1", &wt);
    r.transcript(&launch, "s3", &wt);
    let rows = [
        row("%1", "2.1.246", "running", "s1", &launch, "101", ""),
        row("%2", "claude", "running", "s2", &launch, "102", &opt),
        row("%3", "claude", "-", "s3", &launch, "103", ""),
        row("%4", "claude", "running", "s4", &gone, "104", ""),
        row("%5", "claude", "running", "-", &launch, "105", ""),
    ];
    std::fs::write(r.t.0.join("rows"), rows.join("\n") + "\n").unwrap();
    let want = [("%1", &wt), ("%2", &opt), ("%3", &wt), ("%4", &gone), ("%5", &launch)];
    for (id, dir) in want {
        assert_eq!(board_dir(&r, id), *dir, "the board's {id}");
        assert_eq!(r.run(&["workdir", id]), (Some(0), format!("{dir}\n")), "workdir {id}");
    }
}

/// `claude agents --json` costs hundreds of ms: `workdir` never runs it, even
/// for a pane with no `@cockpit_session`, where the board does.
#[test]
fn workdir_never_asks_claude_agents() {
    let r = Rig::new("noclaude");
    let launch = r.dir("main");
    std::fs::write(r.t.0.join("rows"), row("%5", "claude", "running", "-", &launch, "105", "") + "\n").unwrap();
    assert_eq!(r.run(&["workdir", "%5"]), (Some(0), format!("{launch}\n")));
    assert_eq!(r.claude_calls(), "");
}

/// #2467: every pane gets its folder by the one rule: a shell, which the board does not count
/// (no @panestate), gets its @cockpit_dir when that is a folder, else its cwd, and `--source`
/// names which. Exit 4 and nothing on stdout only for a pane that is not there, an exit no older
/// board gives; exit 2 for a bad id.
#[test]
fn workdir_answers_every_pane_and_exits_4_only_for_no_pane() {
    let r = Rig::new("exits");
    let (launch, hand) = (r.dir("main"), r.dir("hand"));
    let shell = row("%6", "bash", "-", "-", &launch, "106", "");
    let declared = row("%8", "bash", "-", "-", &launch, "108", &hand);
    std::fs::write(r.t.0.join("rows"), format!("{shell}\n{declared}\n")).unwrap();
    assert_eq!(r.run(&["workdir", "%6"]), (Some(0), format!("{launch}\n")), "a shell");
    assert_eq!(
        r.run(&["workdir", "%8"]),
        (Some(0), format!("{hand}\n")),
        "a shell with @cockpit_dir"
    );
    assert_eq!(r.run(&["workdir", "--source", "%6"]), (Some(0), format!("{launch}\tpane-cwd\n")));
    assert_eq!(r.run(&["workdir", "--source", "%8"]), (Some(0), format!("{hand}\tdeclared\n")));
    let _ = std::fs::remove_file(r.t.0.join("ps-calls"));
    assert_eq!(r.run(&["workdir", "%9"]), (Some(4), String::new()), "no such pane");
    assert!(!r.t.0.join("ps-calls").exists(), "a missing pane forks no ps");
    for bad in [&["workdir"][..], &["workdir", "6"], &["workdir", "%"], &["workdir", "%6", "%7"]] {
        assert_eq!(r.run(bad), (Some(2), String::new()), "{bad:?}: the usage goes to stderr");
    }
}

/// #507: a wrapper pane the hooks marked (@panestate, a command that is not an
/// agent's) is an agent without its process tree, and the tree only decides
/// `ended`, which workdir never reads: workdir forks no `ps` for it. The board
/// still does (tests/forks_ended.rs). An unmarked `node` pane first: its tree is
/// the agent test itself, so it must reach the stub, or a count of 0 below would
/// prove nothing.
#[test]
fn workdir_forks_no_ps_for_a_marked_wrapper_pane() {
    let r = Rig::new("wrapper");
    let launch = r.dir("main");
    let forks = || std::fs::read_to_string(r.t.0.join("ps-calls")).map_or(0, |s| s.lines().count());
    let unmarked = row("%6", "node", "-", "-", &launch, "106", "");
    let wrapper = row("%7", "node", "running", "-", &launch, "107", "");
    std::fs::write(r.t.0.join("rows"), format!("{unmarked}\n{wrapper}\n")).unwrap();
    std::fs::write(r.t.0.join("ps"), "106 1 node\n107 1 node\n").unwrap();
    assert_eq!(r.run(&["workdir", "%6"]), (Some(0), format!("{launch}\n")), "an unmarked node pane");
    assert!(forks() >= 1, "the unmarked pane's tree never reached the ps stub");
    let _ = std::fs::remove_file(r.t.0.join("ps-calls"));
    assert_eq!(r.run(&["workdir", "%7"]), (Some(0), format!("{launch}\n")));
    assert_eq!(forks(), 0, "workdir forked ps for a pane it already knows is an agent's");
}

/// #507: an agent's dir that is not on disk is no agent's answer. The pane then takes the rule of
/// any other pane (#2467): with no @cockpit_dir, its cwd, unchecked, which here is that same path.
/// Before, workdir exited 1. Rows: a launch dir since removed, and one whose name is not UTF-8,
/// which tmux's lossy decode turns into a path that is not there.
#[test]
fn workdir_gives_an_agent_whose_dir_is_not_on_disk_its_cwd_unchecked() {
    use std::os::unix::ffi::OsStrExt;
    let r = Rig::new("gone");
    let gone = r.dir("gone");
    std::fs::remove_dir(&gone).unwrap();
    let mut raw = r.t.0.as_os_str().as_bytes().to_vec();
    raw.extend_from_slice(b"/bad\xffname");
    std::fs::create_dir(std::ffi::OsStr::from_bytes(&raw)).unwrap();
    let mut rows = (row("%1", "claude", "running", "-", &gone, "101", "") + "\n").into_bytes();
    let bad = row("%2", "claude", "running", "-", "@BAD@", "102", "") + "\n";
    let at = bad.find("@BAD@").unwrap();
    rows.extend_from_slice(&bad.as_bytes()[..at]);
    rows.extend_from_slice(&raw);
    rows.extend_from_slice(&bad.as_bytes()[at + 5..]);
    std::fs::write(r.t.0.join("rows"), rows).unwrap();
    let lossy = String::from_utf8_lossy(&raw).into_owned();
    assert!(!std::path::Path::new(&lossy).exists(), "the lossy name is a path that is not there");
    assert_eq!(r.run(&["workdir", "%1"]), (Some(0), format!("{gone}\n")), "a removed dir");
    assert_eq!(r.run(&["workdir", "%2"]), (Some(0), format!("{lossy}\n")), "a non-UTF-8 dir");
}

/// #2467: a read tmux does not answer is no gone pane: exit 3 and nothing on stdout, which
/// lib/workdir.sh's pane_workdir gives as "tmux could not read the pane".
#[test]
fn workdir_exits_3_when_tmux_cannot_read_the_pane() {
    let mut r = Rig::new("unread");
    let launch = r.dir("main");
    std::fs::write(r.t.0.join("rows"), row("%6", "bash", "-", "-", &launch, "106", "") + "\n").unwrap();
    r.env.push(("STUB_READ_FAIL", "1".into()));
    assert_eq!(r.run(&["workdir", "%6"]), (Some(3), String::new()));
}

/// #2467: an agent list tmux does not answer leaves the agent test blind, and an agent's pane
/// would read as no agent's and get the plain rule's folder: exit 3 and nothing on stdout, as
/// for a read that fails. Rows: an agent's pane and a shell's.
#[test]
fn workdir_exits_3_when_tmux_cannot_read_the_agent_list() {
    let mut r = Rig::new("nolist");
    let launch = r.dir("main");
    let rows = [
        row("%5", "claude", "running", "-", &launch, "105", ""),
        row("%6", "bash", "-", "-", &launch, "106", ""),
    ];
    std::fs::write(r.t.0.join("rows"), rows.join("\n") + "\n").unwrap();
    r.env.push(("STUB_LIST_FAIL", "1".into()));
    assert_eq!(r.run(&["workdir", "%5"]), (Some(3), String::new()), "an agent's pane");
    assert_eq!(r.run(&["workdir", "%6"]), (Some(3), String::new()), "a shell's pane");
}

/// #1066: started by hand with a caller's COCKPIT_LOG kept, this binary's
/// runs of the built binary write no line there: each run's child gets none.
#[test]
fn a_kept_cockpit_log_gets_no_line() {
    let log = std::env::temp_dir().join(format!("cockpit-kept-log-{}", std::process::id()));
    std::fs::write(&log, "marker\n").unwrap();
    let canary = log.display().to_string();
    let ran = fake::run_by_hand("workdir_is_the_boards_dir_for_every_kind_of_pane", &[("COCKPIT_LOG", &canary)]);
    let left = std::fs::read_to_string(&log).unwrap();
    std::fs::remove_file(&log).unwrap();
    assert_eq!((ran.0, left.as_str()), (Some(0), "marker\n"), "{}", ran.1);
}

/// #1066: this binary's tests, started again by hand with a canary XDG_CACHE_HOME holding
/// an agents cache, as a caller who exports one starts them: no test opens or writes it.
#[test]
fn the_tests_leave_the_callers_cache_alone() {
    assert_eq!(fake::tests_leave_alone(&["XDG_CACHE_HOME"]), Vec::<String>::new());
}

/// #1374: a row one field short of FIELDS is not the board's format: no whole read, so exit 3 and
/// nothing on stdout, never the folder of a pane taken for no agent's (#2467).
#[test]
fn workdir_exits_3_for_a_row_one_field_short() {
    let r = Rig::new("short");
    let launch = r.dir("main");
    let whole = row("%5", "claude", "running", "-", &launch, "105", "");
    let short = whole.rsplit_once('\u{1f}').unwrap().0;
    std::fs::write(r.t.0.join("rows"), format!("{short}\n")).unwrap();
    assert_eq!(r.run(&["workdir", "%5"]), (Some(3), String::new()));
}
