//! #1352: the `<repo>` block's path probe answers only for paths under the repo's
//! root, and the block names its checkout kind. Each test makes its own temp folders.
use cockpit_tui::panel::capture::{Repo, repo_state_within};
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

/// A temp folder, removed on drop.
struct Dir(PathBuf);

impl Dir {
    fn new(tag: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("cockpit-repo-root-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Dir(d.canonicalize().unwrap())
    }

    fn at(&self, name: &str) -> String {
        self.0.join(name).display().to_string()
    }

    fn write(&self, name: &str) {
        let p = self.0.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "x\n").unwrap();
    }

    fn git(&self, args: &[&str]) {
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
    }

    /// A repo on `main` with `src/a.rs` committed.
    fn repo(tag: &str) -> Dir {
        let r = Dir::new(tag);
        r.git(&["init", "-q", "-b", "main"]);
        r.write("src/a.rs");
        r.git(&["add", "-A"]);
        r.git(&["commit", "-q", "-m", "first"]);
        r
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The product's 300 ms budget leaves a part out on a loaded box (#596).
fn block(dir: &str, screen: &str) -> String {
    repo_state_within(dir, screen, Duration::from_secs(10))
}

/// The `paths on screen:` lines, trimmed; empty when the block has none.
fn probed(block: &str) -> Vec<String> {
    let mut it = block.lines().skip_while(|l| *l != "paths on screen:").skip(1);
    std::iter::from_fn(|| it.next()?.strip_prefix("  ").map(|l| l.trim().to_string())).collect()
}

#[test]
fn a_symlink_out_of_the_root_gets_no_answer() {
    let (r, out) = (Dir::repo("link"), Dir::new("link-out"));
    out.write("secret.txt");
    std::os::unix::fs::symlink(&out.0, r.0.join("link")).unwrap();
    let got = probed(&block(&r.at(""), "link/secret.txt ./link/gone.md src/a.rs"));
    assert_eq!(got, ["exists: src/a.rs"]);
}
