//! data/fleet.rs against scratch repos: the facts a list row draws, and the
//! rule that two panes on one root cost one diff scan.
mod fake;

use cockpit_tui::data::Field;
use cockpit_tui::data::fleet::{scan, stat_text};
use std::path::PathBuf;
use std::process::Command;

struct Repo(PathBuf);

impl Repo {
    fn new(tag: &str) -> Repo {
        let dir = std::env::temp_dir().join(format!("cockpit-fleet-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let r = Repo(dir);
        r.git(&["init", "-q", "-b", "main", "."]);
        r.write("f", "a\n");
        r.git(&["add", "-A"]);
        r.git(&["-c", "user.name=t", "-c", "user.email=t@e", "commit", "-q", "-m", "init"]);
        r
    }
    fn git(&self, args: &[&str]) {
        let ok = Command::new("git")
            .arg("-C")
            .arg(&self.0)
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?}");
    }
    fn write(&self, name: &str, body: &str) {
        std::fs::write(self.0.join(name), body).unwrap();
    }
    fn path(&self) -> String {
        self.0.display().to_string()
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn row(path: &str) -> String {
    let (loc, pm, _) = scan(&[path.to_string()]).facts.remove(path).unwrap();
    stat_text(&loc, &pm)
}

#[test]
fn a_clean_repo_reads_clean() {
    assert_eq!(row(&Repo::new("clean").path()), "clean");
}

#[test]
fn a_dirty_repo_reads_added_and_deleted() {
    let r = Repo::new("dirty");
    r.write("f", "a\nb\nc\n");
    assert_eq!(row(&r.path()), "+2 -0");
}

/// #454 item 10b, the owner's pick: `+a -d` counts tracked changes only; an
/// untracked file shows only in `?N new`, its lines nowhere.
#[test]
fn untracked_files_are_named_new_and_never_counted_in_the_lines() {
    let r = Repo::new("untracked");
    r.write("n1", "x\n");
    r.write("n2", "y\nz\n");
    assert_eq!(row(&r.path()), "?2 new", "untracked only");
    r.write("f", "a\nb\nc\n");
    assert_eq!(row(&r.path()), "+2 -0 ?2 new", "beside a tracked change: its +2 alone");
}

#[test]
fn a_directory_outside_any_repo_reads_no_repo() {
    let d = std::env::temp_dir().join(format!("cockpit-fleet-norepo-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    // an ancestor repo would claim it; the scratch dir sits under $TMPDIR
    let p = d.display().to_string();
    let got = scan(std::slice::from_ref(&p)).facts.remove(&p).unwrap();
    std::fs::remove_dir_all(&d).unwrap();
    assert_eq!(stat_text(&got.0, &got.1), "no repo");
    assert_eq!(got.2, "");
}

#[test]
fn the_branch_and_root_come_back_with_the_stat() {
    let r = Repo::new("facts");
    let (loc, _, root) = scan(&[r.path()]).facts.remove(&r.path()).unwrap();
    assert!(loc.ends_with("⑂main"), "{loc}");
    assert_eq!(root, r.path());
}

fn loc(path: &str) -> String {
    scan(&[path.to_string()]).facts.remove(path).unwrap().0
}

fn name(r: &Repo) -> String {
    r.0.file_name().unwrap().to_string_lossy().into_owned()
}

#[test]
fn a_linked_worktree_reads_main_repo_branch_and_worktree_name() {
    let r = Repo::new("wtrow");
    let wt = r.0.with_file_name(format!("{}-wt", name(&r)));
    let _ = std::fs::remove_dir_all(&wt);
    r.git(&["worktree", "add", "-q", "-b", "feat", wt.to_str().unwrap()]);
    let p = wt.display().to_string();
    let (l, _, root) = scan(std::slice::from_ref(&p)).facts.remove(&p).unwrap();
    let wt_name = wt.file_name().unwrap().to_string_lossy().into_owned();
    std::fs::remove_dir_all(&wt).unwrap();
    assert_eq!(l, format!("{}⑂feat · wt {wt_name}", name(&r)));
    assert_eq!(root, p);
}

#[test]
fn a_subdirectory_of_the_main_checkout_is_not_a_worktree() {
    // rev-parse prints the common dir relative to the subdirectory: `../.git`
    let r = Repo::new("wtsub");
    std::fs::create_dir(r.0.join("sub")).unwrap();
    let sub = r.0.join("sub").display().to_string();
    assert_eq!(loc(&sub), format!("{}⑂main", name(&r)));
}

#[test]
fn a_detached_head_reads_as_its_short_sha() {
    let r = Repo::new("detached");
    r.git(&["checkout", "-q", "--detach"]);
    let sha = Command::new("git")
        .arg("-C")
        .arg(&r.0)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap()
        .stdout;
    let sha = String::from_utf8(sha).unwrap();
    assert_eq!(loc(&r.path()), format!("{}⑂@{}", name(&r), &sha[..7]));
}

#[test]
fn an_unborn_repo_keeps_its_row_and_names_its_branch() {
    let d = std::env::temp_dir().join(format!("cockpit-fleet-unborn-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let ok = Command::new("git")
        .arg("-C")
        .arg(&d)
        .args(["init", "-q", "-b", "main"])
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .status()
        .unwrap();
    let got = loc(&d.display().to_string());
    std::fs::remove_dir_all(&d).unwrap();
    assert!(ok.success());
    // #2467: the branch comes from HEAD, born or not
    assert_eq!(got, format!("cockpit-fleet-unborn-{}⑂main", std::process::id()));
}

#[test]
fn two_panes_on_one_root_are_scanned_once() {
    let r = Repo::new("shared");
    std::fs::create_dir(r.0.join("sub")).unwrap();
    let sub = r.0.join("sub").display().to_string();
    r.write("f", "a\nb\n");
    let s = scan(&[r.path(), sub.clone(), r.path()]);
    assert_eq!(s.stats, 1, "one root, one diff scan");
    assert_eq!(s.facts.len(), 2, "both paths answered");
    assert_eq!(s.facts[&sub], s.facts[&r.path()]);
}

#[test]
fn two_roots_are_two_scans_and_nothing_is_one_scan_less() {
    let (a, b) = (Repo::new("two-a"), Repo::new("two-b"));
    assert_eq!(scan(&[a.path(), b.path()]).stats, 2);
    let none = scan(&[]);
    assert_eq!((none.stats, none.facts.len()), (0, 0));
}

/// #452 review: a relative path would be read against the board's own cwd, so
/// it gets no git facts at all. That a relative candidate never counts is
/// tests/workdir_choose.rs's row (#1377).
#[test]
fn a_relative_path_gets_no_facts() {
    // the test runs inside a checkout, so "." would describe it
    let s = scan(&[".".to_string()]);
    assert_eq!((s.facts["."].clone(), s.stats), (Default::default(), 0));
}

/// #2094: a rig for the board binary, as tests/locate.rs builds one: a stub tmux that lists
/// one claude pane working in `w`, and a stub git that answers the fleet probe's one
/// rev-parse with a git dir and a common dir that do not exist, as after a worktree's
/// removal between rev-parse and the board's read of them. Every other git call fails.
struct Unresolved(fake::Scratch);

/// [`Unresolved`] in a fresh folder named for `tag`.
fn unresolved(tag: &str) -> Unresolved {
    let d = fake::Scratch::fresh(PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("fleet-{tag}-{}", std::process::id())));
    std::fs::create_dir_all(d.join("bin")).unwrap();
    std::fs::create_dir_all(d.join("w")).unwrap();
    let s = d.display();
    let w = format!("{s}/w");
    let row = fake::board_row_at(&[
        (Field::Id, "%1"),
        (Field::Wher, "w:0"),
        (Field::Name, "win"),
        (Field::Cmd, "claude"),
        (Field::State, "running"),
        (Field::Title, "-"),
        (Field::Msg, "-"),
        (Field::Sess, "s1"),
        (Field::Path, &w),
        (Field::Pid, "100"),
        (Field::Review, "-"),
        (Field::Queued, "-"),
        (Field::Win, "@1"),
    ]);
    std::fs::write(d.join("rows"), row + "\n").unwrap();
    fake::stub_tmux(
        &d.join("bin/tmux"),
        &format!(
            "{listed}case \"$1\" in\n\
             list-panes) listed \"$@\" < '{s}/rows' ;;\n\
             display-message) grep -a \"^$4$(printf '\\037')\" '{s}/rows' ;;\n\
             show-option) case \"$3\" in -t) ;; *) printf '|claude|' ;; esac ;;\n\
             esac\n",
            listed = fake::LISTED
        ),
    );
    fake::write_exec(
        &d.join("bin/git"),
        &format!(
            "#!/bin/sh\ncase \" $* \" in *' --absolute-git-dir '*) ;; *) exit 1 ;; esac\n\
             printf '%s\\n' '{w}' '{s}/gone/.git/worktrees/w' '{s}/gone/.git'\n"
        ),
    );
    fake::write_exec(&d.join("bin/claude"), "#!/bin/sh\nprintf '[]'\n");
    fake::write_exec(&d.join("bin/ps"), "#!/bin/sh\n");
    Unresolved(d)
}

impl Unresolved {
    /// The board binary's stdout for `args`, under the rig's tmux, git and HOME.
    fn run(&self, args: &[&str]) -> String {
        let s = self.0.display();
        let o = Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
            .args(args)
            .env("PATH", format!("{s}/bin:{}", std::env::var("PATH").unwrap_or_default()))
            .env("COCKPIT_TMUX", format!("{s}/bin/tmux"))
            .env("HOME", s.to_string())
            .env("COCKPIT_READONLY", "1")
            .env("XDG_STATE_HOME", format!("{s}/state"))
            .env("COCKPIT_PROC_DIR", format!("{s}/proc"))
            .env_remove("XDG_CACHE_HOME")
            .output()
            .unwrap();
        assert_eq!(o.status.code(), Some(0), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).into_owned()
    }
}

/// #2094: a folder whose git dirs do not resolve names no repo and no branch. `--json`
/// gives it an empty `loc` and the stat word `unresolved` as its `diff`, never the
/// folder's own name as a main checkout.
#[test]
fn json_gives_a_folder_whose_git_dirs_do_not_resolve_no_loc_and_unresolved() {
    let r = unresolved("json");
    let v: serde_json::Value = serde_json::from_str(&r.run(&["--json"])).unwrap();
    let p = v.as_array().unwrap().iter().find(|o| o["id"] == "%1").expect("the pane");
    assert_eq!((p["loc"].as_str(), p["diff"].as_str()), (Some(""), Some("unresolved")), "{p}");
}

/// #2094: `--rows` carries the same two fields, the loc and the diff, last on the line.
#[test]
fn rows_give_a_folder_whose_git_dirs_do_not_resolve_no_loc_and_unresolved() {
    let r = unresolved("rows");
    let out = r.run(&["--rows"]);
    let line = out.lines().find(|l| l.split('\t').nth(1) == Some("%1")).expect("the pane's line");
    let f: Vec<&str> = line.split('\t').collect();
    assert_eq!(&f[6..], ["", "unresolved"], "{line:?}");
}
