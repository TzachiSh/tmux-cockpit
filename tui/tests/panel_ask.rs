//! The viewer's `?` in the panel (#365 child 4): the lines read for a question,
//! the envelope, the read-only call it makes, and the Q&A it opens. No tmux,
//! no claude: files are scratch files, the app is driven by keys.
mod fake;

use cockpit_tui::panel::app::App;
use cockpit_tui::panel::ask;
use cockpit_tui::panel::capture::Capture;
use std::path::PathBuf;

/// A scratch dir under the temp dir, removed on drop.
struct Dir(PathBuf);

impl Dir {
    /// Every test here that reaches the product builds one first, so this is
    /// where the binary takes its one environment (#957): the developer's HOME,
    /// prompt overrides and COCKPIT_PANEL_MODEL answer no test.
    fn new(tag: &str) -> Dir {
        fake::fixed_env();
        let d = std::env::temp_dir().join(format!("cockpit-panel-ask-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Dir(d.canonicalize().unwrap())
    }

    fn file(&self, rel: &str, body: &str) -> PathBuf {
        let p = self.0.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, body).unwrap();
        p
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A repo: a `.git` beside `src/x.rs`.
fn repo(tag: &str, body: &str) -> (Dir, PathBuf) {
    let d = Dir::new(tag);
    std::fs::create_dir_all(d.0.join(".git")).unwrap();
    let f = d.file("src/x.rs", body);
    (d, f)
}

// ---------------------------------------------------------------- the lines

// ---------------------------------------------------------------- the envelope

// ---------------------------------------------------------------- the panel

// ---------------------------------------------------------------- the arguments

// ------------------------------------------------- review-464: floor, redaction, cut

/// Redaction runs on each line before any cut: a key straddling the cut never
/// goes out as a prefix too short to match.
#[test]
fn a_key_at_the_cut_is_hidden_whole() {
    let key = format!("sk-ant-{}", "A".repeat(60));
    let line = format!("{} {key}", "x".repeat(ask::MAX_BYTES - 12));
    let (_d, f) = repo("keycut", &format!("{line}\n"));
    let a = ask::load(&f, 1, 1).unwrap();
    assert!(!a.code.contains("sk-ant"), "a key prefix went out");
    assert!(a.hidden >= 1);
}

/// The ^Z state holds the redacted lines, never the secret. It also names the
/// repo, whose path sits under the temp dir and can hold any word, so the path
/// is swapped for a fixed word and all the rest is searched (#910). The swap is
/// checked too: the word sits in the `repo` field, before the code line as
/// redaction leaves it.
#[test]
fn a_hidden_ask_keeps_no_secret() {
    let (d, f) = repo("hidesecret", "let token=abcdef123456;\n");
    let mut a = App::new("%3", Capture::default());
    a.ask_open(ask::load(&f, 1, 1).unwrap());
    let body = cockpit_tui::panel::action::hide_body(&a, 0).unwrap();
    let kept = body.replace(d.0.to_str().unwrap(), "REPO");
    let code = r#"\"repo\":\"REPO\",\"code\":\"1 let token=[hidden]\","#;
    assert_eq!((kept.contains("abcdef123456"), kept.contains(code)), (false, true), "{kept}");
}
