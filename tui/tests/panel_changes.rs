//! The what-changed collector (#1000): fixture repos made under the temp dir,
//! never the user's, and a stand-in `gh` started by its full path with the
//! rig's folder first on the PATH its spawn sees. No row reaches a real gh: it
//! would call GitHub as the developer.
mod fake;
use cockpit_tui::panel::changes::{Changes, Collector, Gh};

use cockpit_tui::panel::changes::{mark_seen, repo_key};

use fake::{Scratch, assert_gh_is_the_rigs, rig_path, write_exec};
use std::ffi::OsString;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// 2025-11-13T02:13:20Z, the clock every row starts at.
const T0: u64 = 1_763_000_000;

/// A stand-in gh: counts its starts, keeps the PATH and the argv it saw, and
/// prints the file beside it named after its first word.
const GH: &str = r#"#!/bin/sh
echo x >> "$0.started"
printf '%s\n' "$PATH" > "$0.path"
printf '%s\n' "$*" >> "$0.argv"
cat "$0.$1"
"#;

fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

/// A commit with `msg` as its subject, and its full sha.
fn commit(dir: &Path, msg: &str) -> String {
    git(dir, &["commit", "-q", "--allow-empty", "-m", msg]);
    git(dir, &["rev-parse", "HEAD"])
}

struct Rig {
    s: Scratch,
    bin: PathBuf,
    path: OsString,
    clock: Arc<AtomicU64>,
}

impl Rig {
    /// A rig whose gh has `body`, with `[]` for every list it is asked for.
    fn with(tag: &str, body: &str) -> Rig {
        let name = format!("cockpit-changes-{tag}-{}", std::process::id());
        let s = Scratch::fresh(std::env::temp_dir().join(name));
        let bin = s.join("rig/bin");
        std::fs::create_dir_all(&bin).unwrap();
        write_exec(&bin.join("gh"), body);
        for w in ["pr", "issue", "run"] {
            std::fs::write(bin.join(format!("gh.{w}")), "[]").unwrap();
        }
        let path = OsString::from(rig_path(&bin));
        assert_gh_is_the_rigs(&path, &s.join("rig"));
        Rig {
            s,
            bin,
            path,
            clock: Arc::new(AtomicU64::new(T0)),
        }
    }

    fn new(tag: &str) -> Rig {
        Rig::with(tag, GH)
    }

    fn store(&self) -> PathBuf {
        self.s.join("store")
    }

    fn gh(&self) -> Gh {
        let program = self.bin.join("gh").into_os_string();
        Gh {
            program,
            path: Some(self.path.clone()),
            budget: Duration::from_secs(20),
        }
    }

    fn collector(&self) -> Collector {
        let clock = self.clock.clone();
        Collector::new(self.gh(), Some(self.store()), Box::new(move || clock.load(Ordering::SeqCst)))
    }

    /// A repo under the rig with one commit; origin on github.com when `origin`.
    fn repo(&self, name: &str, origin: bool) -> PathBuf {
        let d = self.s.join(name);
        std::fs::create_dir_all(&d).unwrap();
        git(&d, &["init", "-q", "-b", "main"]);
        if origin {
            git(&d, &["remote", "add", "origin", &format!("https://github.com/o/{name}.git")]);
        }
        commit(&d, "first");
        d
    }

    fn seen(&self, dir: &Path, head: &str, at: u64) {
        mark_seen(&self.store(), &repo_key(dir.to_str().unwrap()), head, at).unwrap();
    }
}

fn collect(c: &mut Collector, dir: &Path) -> Changes {
    c.collect(dir.to_str().unwrap())
}

// ---- git ----

// ---- the folders the listed commits touched (#1612) ----

/// A commit that writes each of `files`, their folders made, with `msg` as its
/// subject, and its full sha.
fn commit_files(dir: &Path, msg: &str, files: &[&str]) -> String {
    for f in files {
        let p = dir.join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, format!("{msg}\n")).unwrap();
    }
    git(dir, &[&["add", "--"][..], files].concat());
    commit(dir, msg)
}

/// The list's folder line, if it has one.
fn folder_line(c: &Changes) -> Option<String> {
    c.lines()
        .into_iter()
        .find(|l| l.starts_with("in: ") || l.starts_with("in, for the "))
}

/// A rig repo whose last-seen record is its first commit.
fn seen_repo(r: &Rig) -> PathBuf {
    let d = r.repo("r", false);
    r.seen(&d, &git(&d, &["rev-parse", "HEAD"]), T0);
    d
}

#[test]
fn folder_names_come_out_redacted_on_one_line() {
    let r = Rig::new("folderclean");
    let d = seen_repo(&r);
    commit_files(&d, "odd", &["sk-ant-MADEUPFAKEFAKE00/k", "new\nline/f"]);
    let want = "in: [hidden]/, new line/";
    assert_eq!(folder_line(&collect(&mut r.collector(), &d)).as_deref(), Some(want));
}

// ---- the last-seen file ----

// ---- gh ----

// ---- failing closed ----

// ---- review fixes: a branch switch is no rewrite ----

// ---- review fixes: the cut comes after redaction ----

// ---- review fixes: the panel's own gh ----

// ---- review fixes: a FIFO at the last-seen path never blocks ----

// ---- review fixes: a detached HEAD says why CI is missing ----

// ---- #1712: the store is a private folder, made or refused ----

// ---- #1934: the reader holds the seen folder to the writer's rule ----
