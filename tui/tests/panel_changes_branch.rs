//! The changes panel's branch read when git fails (#2605): it is gitsafe's one reading of
//! `symbolic-ref --quiet --short HEAD`, so a read that fails or runs past the git budget says
//! so and skips the CI call, and only a detached HEAD says it is detached. A stand-in git first on
//! PATH answers `symbolic-ref` as a row asks and runs the real git for the rest, and a stand-in
//! gh started by its full path answers every list with `[]`. Each row writes PATH under the lock.
mod fake;

use cockpit_tui::panel::changes::{Changes, Collector, Gh, Kind, Note};
use fake::{Scratch, assert_gh_is_the_rigs, rig_path, write_exec};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// A stand-in gh: keeps the argv it saw and prints the file beside it named after its first word.
const GH: &str = r#"#!/bin/sh
printf '%s\n' "$*" >> "$0.argv"
cat "$0.$1"
"#;

/// Runs git found on PATH under the lock, as a row's collect sets PATH to its rig's stand-in git
/// while it holds the lock (#2625).
fn git(dir: &Path, args: &[&str]) {
    let _held = fake::env_lock();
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
}

struct Rig {
    s: Scratch,
    bin: PathBuf,
    gh_path: OsString,
    /// PATH with a git that, for `symbolic-ref`, runs the row's sh and exits with its status.
    git_path: OsString,
}

impl Rig {
    fn new(tag: &str, then: &str) -> Rig {
        // PATH read under the lock: another row's collect holds it with PATH set to that rig's
        // stand-in git, and a rig built from that PATH runs the other rig's git, gone once that
        // row's scratch folder is (#2625)
        let held = fake::env_lock();
        let s = Scratch::fresh(std::env::temp_dir().join(format!("cockpit-changes-branch-{tag}-{}", std::process::id())));
        let bin = s.join("rig/bin");
        std::fs::create_dir_all(&bin).unwrap();
        write_exec(&bin.join("gh"), GH);
        for w in ["pr", "issue", "run"] {
            std::fs::write(bin.join(format!("gh.{w}")), "[]").unwrap();
        }
        let gh_path = OsString::from(rig_path(&bin));
        assert_gh_is_the_rigs(&gh_path, &s.join("rig"));
        let path = std::env::var_os("PATH").unwrap_or_default();
        let real = std::env::split_paths(&path).map(|p| p.join("git")).find(|g| g.is_file());
        let real = real.expect("git on PATH");
        let gbin = s.join("gitbin");
        std::fs::create_dir_all(&gbin).unwrap();
        let body = format!(
            "#!/bin/sh\nfor a; do [ \"$a\" = symbolic-ref ] && {{ {then}; }}; done\nexec '{}' \"$@\"\n",
            real.display()
        );
        write_exec(&gbin.join("git"), &body);
        let git_path = std::env::join_paths(std::iter::once(gbin).chain(std::env::split_paths(&path))).unwrap();
        drop(held);
        Rig { s, bin, gh_path, git_path }
    }

    /// A repo with one commit on main and origin on github.com.
    fn repo(&self) -> PathBuf {
        let d = self.s.join("r");
        std::fs::create_dir_all(&d).unwrap();
        git(&d, &["init", "-q", "-b", "main"]);
        git(&d, &["remote", "add", "origin", "https://github.com/o/r.git"]);
        git(&d, &["commit", "-q", "--allow-empty", "-m", "first"]);
        d
    }

    /// A collector on the rig's gh, its clock stopped, so every collect is inside one floor.
    fn collector(&self) -> Collector {
        let gh = Gh {
            program: self.bin.join("gh").into_os_string(),
            path: Some(self.gh_path.clone()),
            budget: Duration::from_secs(20),
        };
        Collector::new(gh, Some(self.s.join("store")), Box::new(|| 1_763_000_000))
    }

    /// One collect of `dir` by a new collector.
    fn collect(&self, dir: &Path) -> Changes {
        self.collect_in(&mut self.collector(), dir)
    }

    /// One collect of `dir` by `c`, with the rig's git first on PATH, under the lock.
    fn collect_in(&self, c: &mut Collector, dir: &Path) -> Changes {
        let held = fake::env_lock();
        let was = std::env::var_os("PATH").unwrap_or_default();
        // SAFETY: every row of this binary writes PATH under the lock it holds
        unsafe { fake::set_var(&held, "PATH", &self.git_path) };
        let got = c.collect(dir.to_str().unwrap());
        unsafe { fake::set_var(&held, "PATH", &was) };
        got
    }

    /// How many times gh was asked for a run list.
    fn ci_calls(&self) -> usize {
        let argv = std::fs::read_to_string(self.bin.join("gh.argv")).unwrap_or_default();
        argv.lines().filter(|l| l.starts_with("run list")).count()
    }

    /// Whether gh was asked for a run list.
    fn ran_ci(&self) -> bool {
        let argv = std::fs::read_to_string(self.bin.join("gh.argv")).unwrap_or_default();
        argv.lines().any(|l| l.starts_with("run list"))
    }
}

/// Whether a note of `c` reads `text`. By its words, so the rows build on master too.
fn said(c: &Changes, text: &str) -> bool {
    c.notes.iter().any(|n| n.to_string() == text)
}

/// #2605: a branch read that fails is said, the CI call skipped, never "HEAD is detached".
#[test]
fn a_failed_branch_read_is_said_and_asks_no_ci() {
    let r = Rig::new("failed", "exit 128");
    let c = r.collect(&r.repo());
    assert!(said(&c, "git: failed, CI left out"), "{:?}", c.notes);
    assert!(!c.notes.contains(&Note::NoBranch), "{:?}", c.notes);
    assert!(!r.ran_ci());
}

/// #2605: a branch read past the git budget is said as such, the CI call skipped.
#[test]
fn a_branch_read_past_the_budget_is_said_and_asks_no_ci() {
    let r = Rig::new("late", "sleep 5");
    let c = r.collect(&r.repo());
    assert!(said(&c, "git: took too long, CI left out"), "{:?}", c.notes);
    assert!(!c.notes.contains(&Note::NoBranch), "{:?}", c.notes);
    assert!(!r.ran_ci());
}

/// #2605 keeps a detached HEAD's note: symbolic-ref's quiet exit 1.
#[test]
fn a_detached_head_still_says_it_is_detached() {
    let r = Rig::new("detached", "false");
    let d = r.repo();
    git(&d, &["checkout", "-q", "--detach"]);
    let c = r.collect(&d);
    assert!(c.notes.contains(&Note::NoBranch), "{:?}", c.notes);
    assert!(!r.ran_ci());
}

/// #2605 keeps the CI call on a branch: the run list names it.
#[test]
fn on_a_branch_the_ci_call_names_it() {
    let r = Rig::new("named", "false");
    let c = r.collect(&r.repo());
    assert!(!c.notes.contains(&Note::NoBranch), "{:?}", c.notes);
    let argv = std::fs::read_to_string(r.bin.join("gh.argv")).unwrap();
    assert!(argv.lines().any(|l| l.starts_with("run list --branch main ")), "{argv}");
}

/// The stand-in git's mode file: while it exists, symbolic-ref sleeps past the git budget.
const LATE_WHILE: &str = r#"[ -e "$(dirname "$0")/late" ] && sleep 5"#;

/// One CI run, failed, for the stand-in gh's run list.
const ONE_RUN: &str = r#"[{"databaseId":7,"workflowName":"ci","status":"completed","conclusion":"failure"}]"#;

/// Whether `c` holds a CI row.
fn has_ci(c: &Changes) -> bool {
    c.items.iter().any(|i| i.kind == Kind::Ci)
}

/// #2625: a branch read past the budget, then one that answers inside the floor: the second
/// collect keeps no note of the first read's failure.
#[test]
fn a_late_branch_read_is_not_said_again_once_the_read_answers() {
    let r = Rig::new("late-then-ok", LATE_WHILE);
    let d = r.repo();
    let late = r.s.join("gitbin/late");
    std::fs::write(&late, "").unwrap();
    let mut c = r.collector();
    let first = r.collect_in(&mut c, &d);
    assert!(said(&first, "git: took too long, CI left out"), "{:?}", first.notes);
    std::fs::remove_file(&late).unwrap();
    let second = r.collect_in(&mut c, &d);
    assert!(!said(&second, "git: took too long, CI left out"), "{:?}", second.notes);
}

/// #2625: a checkout to another branch inside the floor shows no CI row of the branch before.
#[test]
fn a_checkout_inside_the_floor_shows_no_ci_row_of_the_branch_before() {
    let r = Rig::new("switch", "false");
    std::fs::write(r.bin.join("gh.run"), ONE_RUN).unwrap();
    let d = r.repo();
    let mut c = r.collector();
    let first = r.collect_in(&mut c, &d);
    assert!(has_ci(&first), "{:?}", first.items);
    git(&d, &["checkout", "-q", "-b", "other"]);
    let second = r.collect_in(&mut c, &d);
    assert!(!has_ci(&second), "{:?}", second.items);
}

/// #2625 keeps the floor: two collects on the same branch inside it ask gh for CI once.
#[test]
fn two_collects_on_one_branch_inside_the_floor_ask_ci_once() {
    let r = Rig::new("same", "false");
    std::fs::write(r.bin.join("gh.run"), ONE_RUN).unwrap();
    let d = r.repo();
    let mut c = r.collector();
    let first = r.collect_in(&mut c, &d);
    let second = r.collect_in(&mut c, &d);
    assert!(has_ci(&first) && has_ci(&second), "{:?} {:?}", first.items, second.items);
    assert_eq!(r.ci_calls(), 1);
}
