//! Explore first (#416): a Compose toggle that lets a write read the pane's
//! folder through a read-only profile. Fake claude scripts in temp dirs; no tmux.
mod fake;

use cockpit_tui::data::workdir::WorkDir;
use cockpit_tui::panel::app::{App, EXPLORE_BUDGET_USD, EXPLORE_TIMEOUT, Level, Tile, View};
use cockpit_tui::panel::capture::{Capture, window_kind};
use cockpit_tui::panel::envelope::{Flow, OutType};
use cockpit_tui::panel::prompts::{self, Ctx};
use cockpit_tui::panel::request::{Call, Effort, Fail, Profile, read_dir_ok};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use fake::Scratch;
use std::path::Path;
use std::time::Duration;

/// Every `App` here is built under the binary's one environment (#957): the
/// developer's HOME, prompt overrides and COCKPIT_PANEL_MODEL answer no test.
fn app(cmd: &str, path: &str) -> App {
    fake::fixed_env();
    let cap = Capture {
        name: "work".into(),
        cmd: cmd.into(),
        path: path.into(),
        work: WorkDir {
            dir: path.into(),
            ..Default::default()
        },
        screen: "$ ".into(),
        ..Default::default()
    };
    App::new("%3", cap)
}

fn ctrl(a: &mut App, c: char) {
    a.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL));
}

fn note(a: &App) -> Option<(Level, &str)> {
    a.note.as_ref().map(|n| (n.level, n.text.as_str()))
}

/// Home, then the Compose tile.
fn compose(a: &mut App) {
    let i = a.tiles().iter().position(|t| t.0 == Tile::Compose).unwrap();
    a.key(KeyEvent::from(KeyCode::Char(char::from(b'1' + i as u8))));
    assert_eq!(a.view, View::Compose);
}

fn write_flow() -> Flow {
    Flow::Write {
        draft: "fix it".into(),
        out: OutType::Auto,
    }
}

/// A fork made while another test holds a fake open for writing carries that fd
/// to its exec, which then fails ETXTBSY: writes and spawns take turns, as in panel_request.
static FORK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn forking() -> std::sync::MutexGuard<'static, ()> {
    FORK.lock().unwrap_or_else(|e| e.into_inner())
}

/// `body` as an executable at `path`, written under the fork lock.
fn fake_at(path: &Path, body: &str) {
    let _g = forking();
    fake::write_exec(path, body);
}

/// A fresh temp dir in the shared guard: a failed assert leaves nothing behind.
/// The fixed environment first (#957): a test that runs git in its scratch
/// before it builds an `App` starts that git under it too. No test fails when
/// this call is dropped: what shows it is a log of the reads its children make.
fn scratch(tag: &str) -> Scratch {
    fake::fixed_env();
    let name = format!("cockpit-panel-explore-{tag}-{}", std::process::id());
    Scratch::fresh(std::env::temp_dir().join(name))
}

/// The test above with its fake, its repo and its call's dir in `d`.
fn launched_in(d: &Path) {
    let repo = d.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let fake = d.join("claude");
    // cwd first, and argv renamed in whole: the test never reads a file half written.
    // The folder comes from $0, quoted, never pasted in: sh splits a pasted one at a space (#1202)
    let body = "#!/bin/sh\nd=\"${0%/*}\"\npwd > \"$d/cwd\"\nprintf '%s\\n' \"$@\" > \"$d/argv.tmp\"\n\
                mv \"$d/argv.tmp\" \"$d/argv\"\nexec sleep 1000\n";
    fake_at(&fake, body);
    let call = Call {
        claude: fake.display().to_string(),
        timeout: Duration::from_secs(60),
        dir: Some(d.join("cache")),
        effort: Effort::Medium,
    };
    let mut a = app("bash", &repo.display().to_string());
    compose(&mut a);
    ctrl(&mut a, 'r');
    a.draft = "fix it".into();
    ctrl(&mut a, 's');
    {
        let _g = forking();
        a.launch(&call);
    }
    assert_eq!(a.timeout, EXPLORE_TIMEOUT, "the error line names the explore's limit");
    let argv = (0..1000)
        .find_map(|_| {
            let t = std::fs::read_to_string(d.join("argv")).ok();
            if t.is_none() {
                std::thread::sleep(Duration::from_millis(10));
            }
            t
        })
        .expect("the fake ran");
    let args: Vec<&str> = argv.lines().collect();
    let cwd = std::fs::read_to_string(d.join("cwd")).unwrap_or_default();
    let want = std::fs::canonicalize(call.dir.as_deref().unwrap()).unwrap();
    assert_eq!(
        cwd.trim(),
        want.display().to_string(),
        "the call's cwd is its own dir, never the repo"
    );
    let at = args
        .iter()
        .position(|x| *x == "--system-prompt-file")
        .expect("a system prompt file");
    let want = Profile::read_only(repo.clone(), false, EXPLORE_BUDGET_USD, EXPLORE_TIMEOUT);
    let want = want.argv(Effort::Medium);
    assert_eq!(args[at + 2..], want.iter().map(String::as_str).collect::<Vec<_>>()[..], "{argv}");
    a.stop();
}

/// Compose, ^R on or off, a draft, ^S: a pending write.
fn sent(explore: bool) -> App {
    let mut a = app("bash", "/home/u/proj");
    compose(&mut a);
    if explore {
        ctrl(&mut a, 'r');
    }
    a.draft = "fix it".into();
    ctrl(&mut a, 's');
    assert_eq!(a.view, View::Busy);
    a
}

fn error_hint(a: &App) -> String {
    error(a).1
}

/// The Error view's line and hint.
fn error(a: &App) -> (String, String) {
    match &a.view {
        View::Error { line, hint } => (line.clone(), hint.clone().unwrap_or_default()),
        v => panic!("not an error: {v:?}"),
    }
}

// ---------------------------------------------------------------- Explain reads the folder (#1647)

/// Home's Explain tile, then Enter: an Explain on a `cmd` pane at `path`, pending.
fn explaining(cmd: &str, path: &str) -> App {
    let mut a = app(cmd, path);
    let i = a.tiles().iter().position(|t| t.0 == Tile::Explain).unwrap();
    a.key(KeyEvent::from(KeyCode::Char(char::from(b'1' + i as u8))));
    a.key(KeyEvent::from(KeyCode::Enter));
    assert_eq!(a.view, View::Busy, "{cmd} {path:?}");
    a
}

/// An Explain on a `cmd` pane at `path`, launched on a stand-in claude in `d`:
/// the argv it got, and the App, its call still out.
fn explain_argv(d: &Path, cmd: &str, path: &str) -> (Vec<String>, App) {
    std::fs::create_dir_all(d).unwrap();
    let fake = d.join("claude");
    // argv renamed in whole, the folder from $0, quoted, as launched_in's fake (#1202)
    let body = "#!/bin/sh\nd=\"${0%/*}\"\nprintf '%s\\n' \"$@\" > \"$d/argv.tmp\"\n\
                mv \"$d/argv.tmp\" \"$d/argv\"\nexec sleep 1000\n";
    fake_at(&fake, body);
    let call = Call {
        claude: fake.display().to_string(),
        timeout: Duration::from_secs(60),
        dir: Some(d.join("cache")),
        effort: Effort::Medium,
    };
    let mut a = explaining(cmd, path);
    let out = (0..2000).any(|_| {
        {
            let _g = forking();
            a.launch(&call);
        }
        if a.req.is_none() {
            std::thread::sleep(Duration::from_millis(5));
        }
        a.req.is_some()
    });
    assert!(out, "{cmd}: the call never went out");
    let argv = (0..1000)
        .find_map(|_| {
            let t = std::fs::read_to_string(d.join("argv")).ok();
            if t.is_none() {
                std::thread::sleep(Duration::from_millis(10));
            }
            t
        })
        .expect("the fake ran");
    (argv.lines().map(String::from).collect(), a)
}

/// The panel as drawn at 80 by 20.
fn drawn(a: &App) -> String {
    use cockpit_tui::panel::view::render;
    use cockpit_tui::theme::Theme;
    let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 20)).unwrap();
    t.draw(|f| {
        render(f, f.area(), a, &Theme::fixed(), 0);
    })
    .unwrap();
    t.backend().to_string()
}

// ---------------------------------------------------------------- Explain's reading section (#1649)

/// What an Explain on a `cmd` pane at `path` sends after the Explain prompt: its
/// reading section with the blank line before it, or `""` for none.
fn after_explain(cmd: &str, path: &str) -> String {
    let (system, ..) = explaining(cmd, path).request_parts().unwrap();
    let after = system.strip_prefix(&prompts::explain()).map(str::to_string);
    after.unwrap_or_else(|| panic!("{cmd} {path:?}: the Explain prompt comes first: {system:?}"))
}

// ---------------------------------------------------------------- the folder check (#465)

// ---------------------------------------------------------------- files read (#416)

/// A pane folder and a fake claude that prints `out` on stdout and exits `code`.
fn faked(tag: &str, out: &str, code: i32) -> (Scratch, Call, String) {
    let g = scratch(tag);
    let (call, repo) = faked_in(&g.0, out, code);
    (g, call, repo)
}

/// [`faked`] in `d`, which the caller removes.
fn faked_in(d: &Path, out: &str, code: i32) -> (Call, String) {
    let repo = d.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::write(d.join("out"), out.replace("$R", &repo.display().to_string())).unwrap();
    let fake = d.join("claude");
    // the folder from $0, quoted (#1202)
    let body = format!("#!/bin/sh\ncat >/dev/null\ncat \"${{0%/*}}/out\"\nexit {code}\n");
    fake_at(&fake, &body);
    let call = Call {
        claude: fake.display().to_string(),
        timeout: Duration::from_secs(30),
        dir: Some(d.join("cache")),
        effort: Effort::Medium,
    };
    (call, repo.display().to_string())
}

/// A write on `repo`, explore on or off, launched and polled to its answer.
fn answered(call: &Call, repo: &str, explore: bool) -> App {
    let mut a = app("bash", repo);
    compose(&mut a);
    if explore {
        ctrl(&mut a, 'r');
    }
    a.draft = "fix it".into();
    ctrl(&mut a, 's');
    {
        let _g = forking();
        a.launch(call);
    }
    let done = (0..1000).any(|_| {
        let got = a.poll();
        if !got {
            std::thread::sleep(Duration::from_millis(10));
        }
        got
    });
    assert!(done, "no answer in 10 s");
    a
}

fn read(id: &str, path: &str) -> String {
    format!(
        r#"{{"type":"assistant","message":{{"content":[{{"type":"tool_use","id":"{id}","name":"Read","input":{{"file_path":"{path}"}}}}]}}}}"#
    )
}

fn result(id: &str, error: bool) -> String {
    format!(r#"{{"type":"user","message":{{"content":[{{"type":"tool_result","tool_use_id":"{id}","is_error":{error}}}]}}}}"#)
}

const OK: &str = r#"{"type":"result","subtype":"success","is_error":false,"result":"<prompt>Fix @src/a.rs</prompt>"}"#;
const SPENT: &str = r#"{"type":"result","subtype":"error_max_budget_usd","is_error":true,"errors":["Reached maximum budget ($0.15)"]}"#;

// ---------------------------------------------------------------- the repo, not the pane's folder

fn git_init(dir: &Path) {
    let ok = std::process::Command::new("git")
        .args(["-c", "init.defaultBranch=main", "init", "-q"])
        .arg(dir)
        .status()
        .unwrap();
    assert!(ok.success());
}

/// The folder the explore call would add, from its argv.
fn added(a: &App) -> Option<String> {
    let argv = a.profile_for(&write_flow()).argv(Effort::Medium);
    let i = argv.iter().position(|x| x == "--add-dir")?;
    Some(argv[i + 1].clone())
}

// ---------------------------------------------------------------- a repo's config cannot move the root

/// git in `dir` with `args`, isolated from the user's and the system's config.
fn git(dir: &Path, args: &[&str]) {
    let ok = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "core.hooksPath=/dev/null"])
        .args(["-c", "protocol.file.allow=always", "-c", "init.defaultBranch=main"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(ok.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&ok.stderr));
}

/// `pane` with explore on: the folder its call would add.
fn root_of(pane: &Path) -> Option<String> {
    let mut a = app("bash", &pane.display().to_string());
    a.explore = true;
    added(&a)
}

fn canon(p: &Path) -> String {
    std::fs::canonicalize(p).unwrap().display().to_string()
}

/// `core.worktree=../..` (from the git dir) into a parent that is a repo of its
/// own: its .git exists and holds the pane, and still is not this repo's.
#[test]
fn a_core_worktree_into_a_parent_repo_cannot_widen_the_root() {
    let g = scratch("wt-parent");
    let (outer, inner) = (g.0.join("outer"), g.0.join("outer/inner"));
    std::fs::create_dir_all(&inner).unwrap();
    git(&outer, &["init", "-q"]);
    git(&inner, &["init", "-q"]);
    git(&inner, &["config", "core.worktree", "../.."]);
    assert_eq!(root_of(&inner), Some(inner.display().to_string()));
}
