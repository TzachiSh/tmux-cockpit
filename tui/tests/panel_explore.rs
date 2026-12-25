//! Explore first (#416): a Compose toggle that lets a write read the pane's
//! folder through a read-only profile. Fake claude scripts in temp dirs; no tmux.
mod fake;

use cockpit_tui::data::workdir::WorkDir;
use cockpit_tui::panel::app::App;
use cockpit_tui::panel::capture::Capture;
use cockpit_tui::panel::envelope::{Flow, OutType};

use cockpit_tui::panel::request::Effort;

use fake::Scratch;
use std::path::Path;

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

fn write_flow() -> Flow {
    Flow::Write {
        draft: "fix it".into(),
        out: OutType::Auto,
    }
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

// ---------------------------------------------------------------- Explain reads the folder (#1647)

// ---------------------------------------------------------------- Explain's reading section (#1649)

// ---------------------------------------------------------------- the folder check (#465)

// ---------------------------------------------------------------- files read (#416)

// ---------------------------------------------------------------- the repo, not the pane's folder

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
