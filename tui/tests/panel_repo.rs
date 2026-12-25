//! The write call's `<repo>` block (#413): plain git in the pane's folder, and
//! which paths on the screen exist there. Each test makes its own temp repo.
use cockpit_tui::panel::capture::{repo_state_within, screen_paths};
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, SystemTime};

struct Repo(PathBuf);

impl Repo {
    fn new(tag: &str) -> Repo {
        let d = std::env::temp_dir().join(format!("cockpit-panel-repo-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let r = Repo(d);
        r.git(&["init", "-q", "-b", "main"]);
        r
    }

    fn dir(&self) -> String {
        self.0.display().to_string()
    }

    fn git(&self, args: &[&str]) -> String {
        let o = Command::new("git")
            .arg("-C")
            .arg(&self.0)
            .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    }

    fn write(&self, name: &str, body: &str) {
        let p = self.0.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
    }

    /// An hour ahead: same bytes, a stat the index no longer matches.
    fn stat_dirty(&self, name: &str) {
        let f = std::fs::File::options().write(true).open(self.0.join(name)).unwrap();
        f.set_modified(SystemTime::now() + Duration::from_secs(3600)).unwrap();
    }

    fn commit(&self, name: &str, body: &str, msg: &str) {
        self.write(name, body);
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", msg]);
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A section's lines, trimmed: an unindented `head` line, then lines indented by two.
fn section(block: &str, head: &str) -> Vec<String> {
    let mut it = block.lines().skip_while(|l| *l != head);
    assert!(it.next().is_some(), "no {head} in:\n{block}");
    it.map_while(|l| l.strip_prefix("  ")).map(|l| l.trim().to_string()).collect()
}

fn line<'a>(block: &'a str, key: &str) -> Option<&'a str> {
    block.lines().find_map(|l| l.strip_prefix(key))
}

/// What a test waits for the block. The product's 300 ms `REPO_BUDGET` leaves a
/// part out on a loaded box, and these tests check the parts (#596).
const BUDGET: Duration = Duration::from_secs(10);

/// The block under [`BUDGET`].
fn block(dir: &str, screen: &str) -> String {
    repo_state_within(dir, screen, BUDGET)
}

// The three rows below give master's paths, so they pass on master too. Plain
// quotes, double, single or back, are read word by word, as on master: a quoted
// command or sentence that starts with a path is not one path (#1434 review).

#[test]
fn a_submodules_own_clean_filter_never_runs() {
    let sub = Repo::new("sub-inner");
    sub.commit("f.txt", "x\n", "sub first");
    let r = Repo::new("sub-outer");
    r.commit("a.txt", "a\n", "first");
    r.git(&["-c", "protocol.file.allow=always", "submodule", "add", "-q", &sub.dir(), "sub"]);
    r.git(&["commit", "-q", "-m", "add sub"]);
    let marker = r.0.join("ran");
    let cfg = r.0.join(".git/modules/sub/config").display().to_string();
    r.git(&[
        "config",
        "-f",
        &cfg,
        "filter.mark.clean",
        &format!("touch {}; cat", marker.display()),
    ]);
    r.write(".git/modules/sub/info/attributes", "* filter=mark\n");
    r.stat_dirty("sub/f.txt");
    let _ = block(&r.dir(), "");
    assert!(!marker.exists(), "the submodule's clean filter ran");
}
