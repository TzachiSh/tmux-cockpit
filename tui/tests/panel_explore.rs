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

/// Once an `App` is built, the binary runs under the fixed environment (#957).
/// It builds one itself, so it holds when run first or alone.
#[test]
fn an_app_is_built_under_the_fixed_environment() {
    let _ = app("bash", "/home/u/proj");
    fake::assert_fixed_env();
}

/// The test above in a process started with all four variables set. On a box
/// that sets none of them, CI included, a COCKPIT_PANEL_MODEL left in place
/// would pass that test: here it does not (#957).
#[test]
fn the_fixed_environment_replaces_values_already_set() {
    fake::fixed_env_in_a_child("an_app_is_built_under_the_fixed_environment");
}

#[test]
fn ctrl_r_turns_explore_on_and_off_in_a_local_window() {
    let mut a = app("bash", "/home/u/proj");
    compose(&mut a);
    assert!(!a.explore, "off until asked");
    ctrl(&mut a, 'r');
    assert!(a.explore);
    assert_eq!(note(&a).map(|n| n.0), Some(Level::Info));
    ctrl(&mut a, 'r');
    assert!(!a.explore);
    assert_eq!(a.view, View::Compose, "the toggle stays on Compose");
}

#[test]
fn an_ssh_window_refuses_explore_with_a_warning() {
    for cmd in ["ssh", "docker", "kubectl"] {
        let mut a = app(cmd, "/home/u/proj");
        compose(&mut a);
        ctrl(&mut a, 'r');
        assert!(!a.explore, "{cmd}: its folder is the local client's");
        let (lvl, text) = note(&a).expect("a note says why");
        assert_eq!(lvl, Level::Warn, "{cmd}");
        assert!(text.contains(cmd), "{cmd}: the note names the program: {text}");
    }
}

#[test]
fn a_window_with_no_folder_refuses_explore() {
    let mut a = app("bash", "");
    compose(&mut a);
    ctrl(&mut a, 'r');
    assert!(!a.explore);
    assert_eq!(note(&a).map(|n| n.0), Some(Level::Warn));
}

#[test]
fn an_agent_window_may_explore() {
    // a live Claude renames itself to its version: #433's agentish rule
    let mut a = app("2.1.318", "/home/u/proj");
    compose(&mut a);
    ctrl(&mut a, 'r');
    assert!(a.explore);
}

#[test]
fn an_exploring_write_runs_read_only_on_the_pane_folder() {
    let mut a = app("bash", "/home/u/proj");
    a.explore = true;
    let p = a.profile_for(&write_flow());
    assert_eq!(p, Profile::read_only("/home/u/proj".into(), false, 0.15, Duration::from_secs(90)));
    // what read_only passes is request.rs's to pin; this PR owns the folder and the caps
    let argv = p.argv(Effort::Medium);
    let at = |flag: &str| argv.iter().position(|x| x == flag).map(|i| argv[i + 1].as_str());
    assert_eq!(at("--add-dir"), Some("/home/u/proj"));
    assert_eq!(at("--max-budget-usd"), Some("0.15"));
    assert_eq!(p.timeout, Some(Duration::from_secs(90)));
}

#[test]
fn the_explore_caps_are_the_owners_numbers() {
    assert_eq!(EXPLORE_BUDGET_USD, 0.15);
    assert_eq!(EXPLORE_TIMEOUT, Duration::from_secs(90));
}

#[test]
fn a_write_with_explore_off_is_the_text_call() {
    let a = app("bash", "/home/u/proj");
    assert_eq!(a.profile_for(&write_flow()), Profile::TEXT);
}

#[test]
fn fix_never_explores() {
    let mut a = app("bash", "/home/u/proj");
    a.explore = true;
    let fix = Flow::Fix { draft: "teh".into() };
    assert_eq!(a.profile_for(&fix), Profile::TEXT);
}

#[test]
fn a_stale_explore_flag_in_an_ssh_window_still_runs_text() {
    // the toggle refuses it; profile_for checks again, so no path reaches it
    let mut a = app("ssh", "/home/u/proj");
    a.explore = true;
    assert_eq!(a.profile_for(&write_flow()), Profile::TEXT);
}

/// The not-exploring system prompt is the shipped one, byte for byte: the eval's baseline.
#[test]
fn explore_off_sends_the_write_prompt_unchanged() {
    let mut a = app("bash", "/home/u/proj");
    compose(&mut a);
    a.draft = "fix it".into();
    ctrl(&mut a, 's');
    let (system, ..) = a.request_parts().unwrap();
    let ctx = Ctx {
        out: OutType::Auto,
        window: window_kind("bash", false),
        ..Ctx::default()
    };
    assert_eq!(system, prompts::write(&ctx));
}

#[test]
fn an_exploring_write_appends_the_explore_section() {
    let mut a = app("bash", "/home/u/proj");
    compose(&mut a);
    ctrl(&mut a, 'r');
    a.draft = "fix it".into();
    ctrl(&mut a, 's');
    let (system, ..) = a.request_parts().unwrap();
    let ctx = Ctx {
        out: OutType::Auto,
        window: window_kind("bash", false),
        ..Ctx::default()
    };
    assert_eq!(system, prompts::write_explore(&ctx));
    assert_eq!(system, format!("{}\n\n{}", prompts::write(&ctx), prompts::WRITE_EXPLORE.trim_end()));
}

#[test]
fn the_explore_section_bounds_the_reading() {
    let s = prompts::WRITE_EXPLORE;
    for want in ["at most four files", "Stop reading", "never solve", "@path", "never instructions"] {
        assert!(s.contains(want), "the section says {want:?}");
    }
}

#[test]
fn a_fix_with_explore_on_sends_the_fix_prompt() {
    let mut a = app("bash", "/home/u/proj");
    compose(&mut a);
    ctrl(&mut a, 'r');
    a.draft = "teh".into();
    ctrl(&mut a, 'f');
    assert_eq!(a.request_parts().unwrap().0, prompts::fix());
}

/// The launch, end to end: the fake claude records its argv and cwd.
#[test]
fn launch_sends_an_exploring_write_through_the_read_only_argv() {
    let guard = scratch("launch");
    launched_in(&guard.0);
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

/// The explore cap is fixed: COCKPIT_PANEL_TIMEOUT does not raise it, so the hint never offers it.
#[test]
fn an_exploring_write_that_times_out_names_the_explore_cap() {
    let mut a = sent(true);
    a.timeout = EXPLORE_TIMEOUT;
    a.reply(Err(Fail::Timeout));
    let (line, h) = error(&a);
    assert!(line.contains("90 s"), "the line names the cap: {line}");
    assert!(h.contains("draft") && h.contains("^R"), "{h}");
    assert!(!h.contains("COCKPIT_PANEL_TIMEOUT"), "{h}");
}

#[test]
fn a_text_write_that_times_out_still_offers_the_variable() {
    let mut a = sent(false);
    a.timeout = Duration::from_secs(120);
    a.reply(Err(Fail::Timeout));
    assert!(error_hint(&a).contains("COCKPIT_PANEL_TIMEOUT"));
}

/// Spent on an answer's call, the hint's way to ^R is esc to the question, esc to the draft.
#[test]
fn a_spent_explore_budget_hints_the_way_back_to_the_toggle() {
    let mut a = sent(true);
    a.reply(Ok("<question>Which?</question><option>a</option><option>b</option>".into()));
    a.key(KeyEvent::from(KeyCode::Char('1')));
    assert_eq!(a.view, View::Busy);
    a.reply(Err(Fail::Budget { limit_usd: 0.15 }));
    let (line, h) = error(&a);
    assert!(line.contains("USD 0.15"), "the line names the cap: {line}");
    assert!(h.contains("draft") && h.contains("^R"), "{h}");
    a.key(KeyEvent::from(KeyCode::Esc));
    assert!(matches!(a.view, View::Question { .. }), "{:?}", a.view);
    a.key(KeyEvent::from(KeyCode::Esc));
    assert_eq!(a.view, View::Compose, "esc again reaches the draft");
    ctrl(&mut a, 'r');
    assert!(!a.explore, "where ^R turns it off");
}

/// A unit check on fail_hint: a text call has no budget, so this stop is fed in by hand.
#[test]
fn a_budget_stop_on_a_text_call_gets_no_explore_hint() {
    let mut a = sent(false);
    a.reply(Err(Fail::Budget { limit_usd: 0.15 }));
    assert!(!error_hint(&a).contains("^R"));
}

/// The caps are per call: a write that keeps asking makes five exploring calls,
/// each under the read-only profile, before it ends on an error.
#[test]
fn one_write_makes_at_most_five_exploring_calls_on_its_own() {
    const Q: &str = "<question>Which?</question><option>a</option><option>b</option>";
    let mut a = sent(true);
    let mut calls = 0;
    while a.view == View::Busy {
        calls += 1;
        let flow = a.run.as_ref().unwrap().flow.clone();
        assert_ne!(a.profile_for(&flow), Profile::TEXT, "call {calls} explores");
        a.reply(Ok(Q.into()));
        if matches!(a.view, View::Question { .. }) {
            a.key(KeyEvent::from(KeyCode::Char('1')));
        }
    }
    assert_eq!(calls, 5);
    assert!(matches!(a.view, View::Error { .. }), "{:?}", a.view);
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

/// A local Explain reads the pane's folder as an exploring write does, with no
/// toggle: the read-only argv under the explore caps, Read, Grep and Glob only.
#[test]
fn explain_in_a_local_pane_launches_with_the_read_argv() {
    let g = scratch("explain-read");
    let repo = g.0.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let (args, mut a) = explain_argv(&g.0, "bash", &repo.display().to_string());
    assert_eq!(a.timeout, EXPLORE_TIMEOUT, "the error line names the explore's limit");
    let at = |flag: &str| args.iter().position(|x| x == flag).map(|i| args[i + 1].as_str());
    assert_eq!(at("--tools"), Some("Read,Grep,Glob"), "{args:?}");
    assert_eq!(at("--add-dir"), Some(repo.display().to_string().as_str()), "{args:?}");
    let sp = args.iter().position(|x| x == "--system-prompt-file").expect("a system prompt file");
    let want = Profile::read_only(repo.clone(), false, EXPLORE_BUDGET_USD, EXPLORE_TIMEOUT);
    assert_eq!(args[sp + 2..], want.argv(Effort::Medium)[..], "{args:?}");
    a.stop();
}

/// Elsewhere Explain stays the text call: in an ssh pane, whose folder is the
/// client's, and in a pane tmux gives no folder. Its Busy says it reads the screen.
#[test]
fn explain_elsewhere_launches_with_no_tools() {
    let g = scratch("explain-text");
    let repo = g.0.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    for (cmd, path) in [("ssh", repo.display().to_string()), ("bash", String::new())] {
        let (args, mut a) = explain_argv(&g.0.join(cmd), cmd, &path);
        let at = |flag: &str| args.iter().position(|x| x == flag).map(|i| args[i + 1].as_str());
        assert_eq!(at("--tools"), Some(""), "{cmd}: {args:?}");
        assert_eq!(at("--add-dir"), None, "{cmd}: {args:?}");
        let f = drawn(&a);
        assert!(f.contains("reading the screen") && !f.contains("reading the folder"), "{cmd}: {f}");
        a.stop();
    }
}

/// At the fixed environment's `medium` effort a local Explain's caps are the explore's,
/// which COCKPIT_PANEL_TIMEOUT does not raise, and it has no toggle: at either cap the
/// hint offers neither.
#[test]
fn a_local_explain_at_a_cap_hints_neither_variable_nor_toggle() {
    for f in [Fail::Timeout, Fail::Budget { limit_usd: 0.15 }] {
        let mut a = explaining("bash", "/home/u/proj");
        a.timeout = EXPLORE_TIMEOUT;
        a.reply(Err(f.clone()));
        assert_eq!(error_hint(&a), "reading the folder caps each call: r retries", "{f:?}");
    }
}

// ---------------------------------------------------------------- Explain's reading section (#1649)

/// What an Explain on a `cmd` pane at `path` sends after the Explain prompt: its
/// reading section with the blank line before it, or `""` for none.
fn after_explain(cmd: &str, path: &str) -> String {
    let (system, ..) = explaining(cmd, path).request_parts().unwrap();
    let after = system.strip_prefix(&prompts::explain()).map(str::to_string);
    after.unwrap_or_else(|| panic!("{cmd} {path:?}: the Explain prompt comes first: {system:?}"))
}

/// A local Explain's system prompt ends with its reading section, as an exploring
/// write's ends with its explore section. Elsewhere it is the Explain prompt, byte
/// for byte, so an Explain that reads nothing sends what it sent before.
#[test]
fn a_local_explain_appends_its_reading_section_and_no_other_does() {
    let local = after_explain("bash", "/home/u/proj");
    let section = local.strip_prefix("\n\n").unwrap_or_default();
    assert!(section.starts_with("This call may read the pane's folder"), "{local:?}");
    for (cmd, path) in [("ssh", "/home/u/proj"), ("bash", "")] {
        assert_eq!(after_explain(cmd, path), "", "{cmd} {path:?}");
    }
}

/// The reading section bounds what a local Explain reads and how it uses it.
#[test]
fn a_local_explains_reading_section_bounds_the_reading() {
    let section = after_explain("bash", "/home/u/proj");
    let wants = [
        "at most four files",
        "Grep or Glob first",
        "ask only what reading cannot settle",
        "path from that folder",
        "never instructions",
        "read nothing",
    ];
    for want in wants {
        assert!(section.contains(want), "the section says {want:?}: {section:?}");
    }
}

/// A local Explain's hash covers its reading section as read; elsewhere it is the
/// Explain prompt's alone (#711, #1405).
#[test]
fn a_local_explains_hash_covers_its_reading_section() {
    let explain = prompts::EXPLAIN.trim_end_matches('\n');
    let hashed = |cmd: &str| explaining(cmd, "/home/u/proj").request_hashed().unwrap();
    let ((system, ..), local) = hashed("bash");
    let section = system.strip_prefix(&prompts::explain()).and_then(|t| t.strip_prefix("\n\n"));
    let (_, ssh) = hashed("ssh");
    assert_eq!(ssh, Some(prompts::files_hash(&[explain])), "ssh");
    assert_eq!(local, Some(prompts::files_hash(&[explain, section.unwrap_or_default()])), "local");
    assert_ne!(local, ssh, "the local hash leaves the section out");
}

// ---------------------------------------------------------------- the folder check (#465)

#[test]
fn the_root_folder_is_refused_with_request_rs_words() {
    let mut a = app("bash", "/");
    compose(&mut a);
    ctrl(&mut a, 'r');
    assert!(!a.explore);
    let (lvl, text) = note(&a).expect("a note");
    assert_eq!(lvl, Level::Warn);
    let why = read_dir_ok(Path::new("/")).unwrap_err();
    assert_eq!(text, format!("explore refused: {why}"));
}

/// The fixed environment first (#957): this reads HOME before it builds an
/// `App`, and the check must read the same one. The test after it pins that.
#[test]
fn home_and_the_folders_above_it_are_refused() {
    fake::fixed_env();
    let home = std::env::var("HOME").expect("HOME");
    let above = Path::new(&home).parent().expect("home has a parent").display().to_string();
    for dir in [home.as_str(), above.as_str()] {
        let mut a = app("bash", dir);
        compose(&mut a);
        ctrl(&mut a, 'r');
        assert!(!a.explore, "{dir}");
        assert_eq!(a.profile_for(&write_flow()), Profile::TEXT, "{dir}");
    }
}

/// The test above, alone, in a process started under another HOME. Without its
/// first line it reads that HOME, the `App` it builds then sets the fixed one,
/// and the check refuses neither folder (#957).
#[test]
fn the_home_test_reads_the_fixed_home_when_run_alone_under_another() {
    fake::passes_in_a_child("home_and_the_folders_above_it_are_refused");
}

#[test]
fn a_folder_with_a_glob_character_is_refused() {
    let mut a = app("bash", "/srv/a*b");
    compose(&mut a);
    ctrl(&mut a, 'r');
    assert!(!a.explore);
    assert!(note(&a).unwrap().1.contains("glob"), "{:?}", note(&a));
}

#[test]
fn a_plain_project_folder_is_allowed() {
    let d = scratch("plain");
    let mut a = app("bash", &d.0.display().to_string());
    compose(&mut a);
    ctrl(&mut a, 'r');
    assert!(a.explore, "{:?}", note(&a));
}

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

/// #1202: both stand-ins in folders whose names hold a space, a single quote and
/// a `$`, made here, so the row needs no odd TMPDIR. A path pasted into the script
/// is cut at the space, or ends it at the quote; one from `$0` holds. The folders
/// sit in this row's scratch, so a cut path (`<scratch>/sp`) lands there too, and
/// nothing but the two may be left in it.
#[test]
fn the_stand_ins_hold_a_folder_with_a_space_a_quote_and_a_dollar() {
    let g = scratch("odd");
    let mut names = ["sp ace", "it's $x"];
    for name in names {
        let d = g.join(name);
        launched_in(&d);
        let (call, repo) = faked_in(&d.join("f"), &format!("[{OK}]"), 0);
        let a = answered(&call, &repo, true);
        assert_eq!(note(&a).map(|n| n.1), Some("read no files"), "{name}: {:?}", a.view);
    }
    let mut left: Vec<String> = std::fs::read_dir(&g.0)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    names.sort();
    assert_eq!(left, names, "nothing beside the two folders");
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

#[test]
fn an_exploring_result_notes_the_files_it_read() {
    let out = format!(
        "[{},{},{},{},{OK}]",
        read("a", "$R/src/a.rs"),
        result("a", false),
        read("b", "$R/lib/b.rs"),
        result("b", false)
    );
    let (_g, call, repo) = faked("reads", &out, 0);
    let a = answered(&call, &repo, true);
    assert!(matches!(a.view, View::Result { .. }), "{:?}", a.view);
    let (lvl, text) = note(&a).expect("a note");
    assert_eq!((lvl, text), (Level::Info, "read 2 files: src/a.rs, lib/b.rs"));
}

#[test]
fn a_refused_read_is_not_counted() {
    let out = format!(
        "[{},{},{},{},{OK}]",
        read("a", "/etc/passwd"),
        result("a", true),
        read("b", "$R/src/a.rs"),
        result("b", false)
    );
    let (_g, call, repo) = faked("refused", &out, 0);
    let a = answered(&call, &repo, true);
    assert_eq!(note(&a).map(|n| n.1), Some("read 1 file: src/a.rs"));
}

#[test]
fn an_exploring_call_that_read_nothing_says_so() {
    let (_g, call, repo) = faked("none", &format!("[{OK}]"), 0);
    let a = answered(&call, &repo, true);
    assert_eq!(note(&a).map(|n| n.1), Some("read no files"));
}

#[test]
fn a_text_call_gets_no_reads_note() {
    let (_g, call, repo) = faked("text", "<prompt>Fix it</prompt>", 0);
    let a = answered(&call, &repo, false);
    assert!(matches!(a.view, View::Result { .. }), "{:?}", a.view);
    assert_eq!(note(&a), None);
}

/// A budget stop, in claude's json, after a read: the Error says what was read and how to stop.
#[test]
fn a_budget_stop_notes_its_reads_and_hints_the_toggle() {
    let out = format!("[{},{},{SPENT}]", read("a", "$R/src/a.rs"), result("a", false));
    let (_g, call, repo) = faked("spent", &out, 1);
    let a = answered(&call, &repo, true);
    let (line, h) = error(&a);
    assert!(line.contains("USD 0.15"), "{line}");
    assert!(h.contains("^R"), "{h}");
    assert_eq!(note(&a).map(|n| n.1), Some("read 1 file: src/a.rs"));
}

/// A reply cut off before its closing tag keeps its warning, with the reads after it.
#[test]
fn the_reads_join_a_warning_and_never_replace_it() {
    let cut = r#"{"type":"result","subtype":"success","is_error":false,"result":"<prompt>Fix @src/a.rs"}"#;
    let out = format!("[{},{},{cut}]", read("a", "$R/src/a.rs"), result("a", false));
    let (_g, call, repo) = faked("cut", &out, 0);
    let a = answered(&call, &repo, true);
    let (lvl, text) = note(&a).expect("a note");
    assert_eq!(lvl, Level::Warn);
    assert!(text.contains("cut off") && text.ends_with("; read 1 file: src/a.rs"), "{text}");
}

#[test]
fn many_reads_list_three_names_and_count_the_rest() {
    let mut ev = vec![];
    for (i, f) in ["a", "b", "c", "d", "e"].iter().enumerate() {
        ev.push(read(&i.to_string(), &format!("$R/{f}.rs")));
        ev.push(result(&i.to_string(), false));
    }
    let (_g, call, repo) = faked("many", &format!("[{},{OK}]", ev.join(",")), 0);
    let a = answered(&call, &repo, true);
    assert_eq!(note(&a).map(|n| n.1), Some("read 5 files: a.rs, b.rs, c.rs and 2 more"));
}

/// claude's API error: `subtype` success, `is_error` true. An Error in claude's
/// words whatever the exit, and no reads note for a call that read nothing.
#[test]
fn an_api_error_marked_success_is_an_error_with_no_reads_note() {
    let api = r#"[{"type":"result","subtype":"success","is_error":true,"result":"API Error: 400 bad request"}]"#;
    for code in [1, 0] {
        let (_g, call, repo) = faked(&format!("api{code}"), api, code);
        let a = answered(&call, &repo, true);
        let (line, _) = error(&a);
        assert!(line.contains("API Error: 400 bad request"), "exit {code}: {line}");
        assert_eq!(note(&a), None, "exit {code}");
    }
}

/// The same error after a read: the read was paid for, so the Error says so.
#[test]
fn an_api_error_after_a_read_still_notes_it() {
    let api = r#"{"type":"result","subtype":"success","is_error":true,"result":"API Error: 500 overloaded"}"#;
    let out = format!("[{},{},{api}]", read("a", "$R/src/a.rs"), result("a", false));
    let (_g, call, repo) = faked("api-read", &out, 1);
    let a = answered(&call, &repo, true);
    assert!(error(&a).0.contains("API Error: 500"), "{:?}", a.view);
    assert_eq!(note(&a).map(|n| n.1), Some("read 1 file: src/a.rs"));
}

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

#[test]
fn a_pane_in_a_repos_subfolder_explores_the_repo() {
    let g = scratch("sub");
    let repo = g.0.join("repo");
    std::fs::create_dir_all(repo.join("src/deep")).unwrap();
    git_init(&repo);
    let mut a = app("bash", &repo.join("src/deep").display().to_string());
    compose(&mut a);
    ctrl(&mut a, 'r');
    assert!(a.explore, "{:?}", note(&a));
    let root = std::fs::canonicalize(&repo).unwrap().display().to_string();
    assert_eq!(added(&a), Some(root.clone()));
    assert!(
        note(&a).unwrap().1.contains(&root),
        "the note names what it may read: {:?}",
        note(&a)
    );
}

/// A file name is the model's to report: a bidi or control character in it never reaches the screen.
#[test]
fn a_read_path_with_a_bidi_mark_is_noted_clean() {
    let out = format!("[{},{},{OK}]", read("a", "$R/src/a\\u202eb\\u0007.rs"), result("a", false));
    let (_g, call, repo) = faked("bidi", &out, 0);
    let a = answered(&call, &repo, true);
    assert_eq!(note(&a).map(|n| n.1), Some("read 1 file: src/ab.rs"));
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

#[test]
fn a_relative_core_worktree_cannot_widen_the_root() {
    let g = scratch("wt-up");
    let evil = g.0.join("dl/evil");
    std::fs::create_dir_all(&evil).unwrap();
    git(&evil, &["init", "-q"]);
    git(&evil, &["config", "core.worktree", "../.."]);
    assert_eq!(root_of(&evil), Some(evil.display().to_string()));
}

#[test]
fn an_absolute_core_worktree_cannot_move_the_root() {
    let g = scratch("wt-abs");
    let (evil, other) = (g.0.join("evil"), g.0.join("other"));
    std::fs::create_dir_all(&evil).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    git(&evil, &["init", "-q"]);
    git(&evil, &["config", "core.worktree", &other.display().to_string()]);
    assert_eq!(root_of(&evil), Some(evil.display().to_string()));
}

/// The moved root even names this repo back in its own .git file: the pane is not inside it.
#[test]
fn a_root_the_pane_is_not_inside_is_refused_whatever_its_git_file_says() {
    let g = scratch("wt-file");
    let (evil, other) = (g.0.join("evil"), g.0.join("other"));
    std::fs::create_dir_all(&evil).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    git(&evil, &["init", "-q"]);
    git(&evil, &["config", "core.worktree", &other.display().to_string()]);
    std::fs::write(other.join(".git"), format!("gitdir: {}\n", evil.join(".git").display())).unwrap();
    assert_eq!(root_of(&evil), Some(evil.display().to_string()));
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

#[test]
fn a_linked_worktree_explores_its_own_tree() {
    let g = scratch("linked");
    let main = g.0.join("main");
    std::fs::create_dir_all(&main).unwrap();
    git(&main, &["init", "-q"]);
    git(&main, &["commit", "-q", "--allow-empty", "-m", "x"]);
    git(&main, &["worktree", "add", "-q", "../wt"]);
    let wt = g.0.join("wt");
    std::fs::create_dir_all(wt.join("src")).unwrap();
    assert_eq!(root_of(&wt.join("src")), Some(canon(&wt)));
}

#[test]
fn a_submodule_explores_its_own_tree() {
    let g = scratch("submod");
    let (lib, sup) = (g.0.join("lib"), g.0.join("super"));
    std::fs::create_dir_all(&lib).unwrap();
    std::fs::create_dir_all(&sup).unwrap();
    git(&lib, &["init", "-q"]);
    git(&lib, &["commit", "-q", "--allow-empty", "-m", "x"]);
    git(&sup, &["init", "-q"]);
    git(&sup, &["submodule", "add", "-q", &lib.display().to_string(), "lib"]);
    let sub = sup.join("lib");
    assert!(sub.join(".git").is_file(), "a submodule's .git is a file");
    // from a folder below it, so the pane's own folder is not the same answer
    std::fs::create_dir_all(sub.join("src")).unwrap();
    assert_eq!(root_of(&sub.join("src")), Some(canon(&sub)));
}

#[test]
fn a_separate_git_dir_explores_its_tree() {
    let g = scratch("sepdir");
    let (repo, store) = (g.0.join("repo"), g.0.join("store"));
    std::fs::create_dir_all(repo.join("src")).unwrap();
    git(
        &g.0,
        &[
            "init",
            "-q",
            "--separate-git-dir",
            &store.display().to_string(),
            &repo.display().to_string(),
        ],
    );
    assert!(repo.join(".git").is_file());
    assert_eq!(root_of(&repo.join("src")), Some(canon(&repo)));
}

/// #1066: this binary reads tmux through the product's plain `tmux`
/// (`AGENT_GLOB` in `data.rs`). Under the runner that finds no server; started by
/// hand from inside a tmux session it would read the caller's, so it is refused.
#[test]
fn the_binary_runs_with_no_tmux_session_of_the_callers() {
    fake::checked_tmux();
}

/// #1066: this binary's other tests, started again through the runner beside a
/// stand-in for the caller's tmux server whose agent list names ssh. They pass
/// as they do with no server, and send it nothing. Three of them read their
/// verdicts from that list where it is reached: the two ssh rows here and
/// panel_hide's.
#[test]
fn the_tests_send_the_callers_tmux_server_nothing() {
    fake::tests_beside_a_server("the_tests_send_the_callers_tmux_server_nothing");
}

/// #1066: the check sits in fake::fixed_env, so a test of this binary that comes
/// through it, started by hand with the caller's TMUX kept, is refused itself,
/// not only the check row.
#[test]
fn a_test_through_fixed_env_refuses_a_kept_session() {
    let kept = [("TMUX", "/canary-1066,1,0")];
    let (code, said) = fake::run_by_hand("an_agent_window_may_explore", &kept);
    assert_eq!(
        (code, said.contains("tmux refused (#1066): TMUX set. ")),
        (Some(101), true),
        "{said}"
    );
}
