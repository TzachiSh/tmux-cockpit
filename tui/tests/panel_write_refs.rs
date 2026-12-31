//! A Write carries the prompt basket (#365 child 5, PR 5): a write with refs in the
//! basket sends them in a `<refs>` block, in the form the pane's agent reads
//! (owner's D4), a whole file marked and, while the write explores, a ref
//! outside the folder it may read marked as not read. The basket rides along
//! with a written result that names every ref, for cockpit-panel to clear once
//! the paste lands. No tmux: the basket is set on the App as main would read it.
#[allow(dead_code)] // for its fixed environment only, not write_exec
mod fake;

use cockpit_tui::data::workdir::{Source, WorkDir};
use cockpit_tui::panel::app::{App, View};
use cockpit_tui::panel::capture::Capture;
use cockpit_tui::refs::Ref;
use crossterm::event::{KeyCode, KeyEvent};
use std::path::{Path, PathBuf};

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A temp dir holding `repo/a.rs`, `repo/b.md` and `other/c.rs`, canonical;
/// `repo/.git` marks the project an ask needs. Every test here that reaches
/// the product builds one first, so this is where the binary takes its one
/// environment (#957): the developer's HOME and prompt overrides
/// answer no test.
fn tree(tag: &str) -> Dir {
    fake::fixed_env();
    let d = std::env::temp_dir().join(format!("cockpit-write-refs-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("repo/.git")).unwrap();
    for f in ["repo/a.rs", "repo/b.md", "other/c.rs"] {
        std::fs::create_dir_all(d.join(f).parent().unwrap()).unwrap();
        std::fs::write(d.join(f), "x\ny\nz\n").unwrap();
    }
    Dir(d.canonicalize().unwrap())
}

fn r(d: &Dir, f: &str, lines: Option<(u32, u32)>) -> Ref {
    Ref::new(d.0.join(f), lines, None).unwrap()
}

fn cap(path: &Path) -> Capture {
    Capture {
        name: "claude".into(),
        cmd: "claude".into(),
        path: path.display().to_string(),
        work: WorkDir {
            dir: path.display().to_string(),
            source: Source::Session,
            ..Default::default()
        },
        screen: "$ ".into(),
        // a real Claude Code pane: the board has its facts (#1359)
        agent: Some(Default::default()),
        ..Default::default()
    }
}

// ------------------------------------------------------------ envelope rows

/// #586: a file under a folder named `.env` is refused by `Read(//**/.env)`
/// (probed), so a basket ref to it is noted as not read in the prompt a write
/// sends, end to end through the panel (review-534's test on #659).
#[test]
fn a_ref_under_a_denied_folder_is_noted_not_read() {
    let d = tree("deniedfolder");
    std::fs::create_dir_all(d.0.join("repo/x/.env")).unwrap();
    std::fs::write(d.0.join("repo/x/.env/key"), "K=v\n").unwrap();
    let mut a = compose(&d, false);
    a.basket = vec![r(&d, "repo/x/.env/key", None)];
    // More's fifth row, "Read the project files first", then back to the box
    let keys = [
        KeyCode::Tab,
        KeyCode::Enter,
        KeyCode::Down,
        KeyCode::Down,
        KeyCode::Down,
        KeyCode::Down,
        KeyCode::Enter,
        KeyCode::Esc,
        KeyCode::Enter,
    ];
    keys.map(|k| a.key(KeyEvent::from(k)));
    assert!(a.explore);
    let p = prompt(&a);
    assert!(p.lines().any(|l| l.contains("x/.env/key") && l.contains("not read")), "{p}");
}

// ------------------------------------------------------------- the App side

/// A Compose on `repo` with a.rs:1-2 and b.md in the basket, the draft typed.
fn compose(d: &Dir, claude: bool) -> App {
    let mut a = App::new("%3", cap(&d.0.join("repo")));
    a.basket = vec![r(d, "repo/a.rs", Some((1, 2))), r(d, "repo/b.md", None)];
    a.claude = claude;
    a.view = View::Compose;
    for c in "fix it".chars() {
        a.key(KeyEvent::from(KeyCode::Char(c)));
    }
    a
}

fn prompt(a: &App) -> String {
    a.request_parts().expect("a write is pending").1
}
