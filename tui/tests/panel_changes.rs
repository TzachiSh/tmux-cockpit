//! The what-changed collector (#1000): fixture repos made under the temp dir,
//! never the user's, and a stand-in `gh` started by its full path with the
//! rig's folder first on the PATH its spawn sees. No row reaches a real gh: it
//! would call GitHub as the developer.
mod fake;
use cockpit_tui::panel::changes::{CAP, Changes, Collector, Gh, Item, Kind, More, Note};
use cockpit_tui::panel::changes::{GH_BUDGET, GIT_BUDGET, REFRESH_SECS, SEARCHES_PER_MINUTE};
use cockpit_tui::panel::changes::{github_repo, mark_seen, read_seen, repo_key, seen_dir, utc};
use cockpit_tui::panel::look::{Looks, mark_at};
use fake::{Scratch, assert_gh_is_the_rigs, rig_path, rigs_gh, write_exec};
use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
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

    fn answer(&self, what: &str, json: &str) {
        std::fs::write(self.bin.join(format!("gh.{what}")), json).unwrap();
    }

    fn store(&self) -> PathBuf {
        self.s.join("store")
    }

    /// The store made 0700, as mark_seen makes it, for a row about what is in it: read_seen
    /// takes nothing from a folder that is not private (#1934).
    fn private_store(&self) {
        std::fs::create_dir_all(self.store()).unwrap();
        std::fs::set_permissions(self.store(), std::fs::Permissions::from_mode(0o700)).unwrap();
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

    fn at(&self, t: u64) {
        self.clock.store(t, Ordering::SeqCst);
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

    fn starts(&self) -> usize {
        std::fs::read_to_string(self.bin.join("gh.started"))
            .map(|s| s.lines().count())
            .unwrap_or(0)
    }
}

fn collect(c: &mut Collector, dir: &Path) -> Changes {
    c.collect(dir.to_str().unwrap())
}

fn of(c: &Changes, kinds: &[Kind]) -> Vec<(Kind, String, String)> {
    let mine = c.items.iter().filter(|i| kinds.contains(&i.kind));
    mine.map(|i| (i.kind, i.cite.clone(), i.text.clone())).collect()
}

fn commits(c: &Changes) -> Vec<(String, String)> {
    of(c, &[Kind::Commit]).into_iter().map(|(_, cite, text)| (cite, text)).collect()
}

fn github(c: &Changes) -> Vec<(Kind, String, String)> {
    of(c, &[Kind::Pr, Kind::Issue, Kind::Ci])
}

/// The names in `dir`.
fn names(dir: &Path) -> Vec<OsString> {
    std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name()).collect()
}

fn short(sha: &str) -> String {
    sha[..12].to_string()
}

// ---- git ----

#[test]
fn commits_after_last_seen_are_listed_newest_first_by_short_sha() {
    let r = Rig::new("after");
    let d = r.repo("r", false);
    r.seen(&d, &git(&d, &["rev-parse", "HEAD"]), T0);
    let (two, three) = (commit(&d, "two"), commit(&d, "three"));
    let got = collect(&mut r.collector(), &d);
    let want = [(short(&three), "three".to_string()), (short(&two), "two".to_string())];
    assert_eq!(commits(&got), want);
    assert_eq!(got.head.as_deref(), Some(three.as_str()));
}

#[test]
fn nothing_seen_lists_the_newest_commits() {
    let r = Rig::new("unseen");
    let d = r.repo("r", false);
    let two = commit(&d, "two");
    let got = collect(&mut r.collector(), &d);
    assert_eq!(got.seen, None);
    assert_eq!(commits(&got).len(), 2);
    assert_eq!(commits(&got)[0].0, short(&two));
}

#[test]
fn a_last_seen_at_head_lists_no_commit() {
    let r = Rig::new("athead");
    let d = r.repo("r", false);
    r.seen(&d, &commit(&d, "two"), T0);
    let got = collect(&mut r.collector(), &d);
    assert_eq!((commits(&got), got.more), (vec![], vec![]));
}

#[test]
fn commits_past_the_cap_are_counted_as_and_k_more() {
    assert_eq!(CAP, 20);
    let r = Rig::new("cap");
    let d = r.repo("r", false);
    r.seen(&d, &git(&d, &["rev-parse", "HEAD"]), T0);
    let last: Vec<String> = (0..CAP + 3).map(|i| commit(&d, &format!("c{i}"))).collect();
    let got = collect(&mut r.collector(), &d);
    assert_eq!(commits(&got).len(), CAP);
    assert_eq!(commits(&got)[0].0, short(&last[CAP + 2]));
    assert_eq!(got.more, [(Kind::Commit, More::Exactly(3))]);
    assert!(got.lines().contains(&"and 3 more".to_string()), "{:?}", got.lines());
}

#[test]
fn a_last_seen_sha_reset_away_gives_one_rewritten_item() {
    let r = Rig::new("reset");
    let d = r.repo("r", false);
    let one = git(&d, &["rev-parse", "HEAD"]);
    let two = commit(&d, "two");
    r.seen(&d, &two, T0);
    git(&d, &["reset", "-q", "--hard", &one]);
    commit(&d, "other");
    let want = Item {
        kind: Kind::Rewritten,
        cite: short(&two),
        text: "history rewritten since 2025-11-13T02:13:20Z".into(),
    };
    assert_eq!(collect(&mut r.collector(), &d).items, [want]);
}

#[test]
fn a_last_seen_sha_never_in_the_repo_gives_the_rewritten_item_too() {
    let r = Rig::new("absent");
    let d = r.repo("r", false);
    r.seen(&d, &"ab".repeat(20), T0);
    let got = collect(&mut r.collector(), &d);
    assert_eq!(
        of(&got, &[Kind::Rewritten, Kind::Commit]),
        [(Kind::Rewritten, "abababababab".into(), utc_text(T0))]
    );
}

fn utc_text(t: u64) -> String {
    format!("history rewritten since {}", utc(t))
}

#[test]
fn a_secret_shaped_commit_subject_comes_out_redacted() {
    let r = Rig::new("secret");
    let d = r.repo("r", false);
    commit(&d, "rotate sk-ant-MADEUPFAKEFAKE00 today");
    let got = collect(&mut r.collector(), &d);
    assert_eq!(commits(&got)[0].1, "rotate [hidden] today");
}

#[test]
fn a_dir_outside_a_repo_empty_or_relative_gives_only_the_note() {
    let r = Rig::new("norepo");
    std::fs::create_dir_all(r.s.join("plain")).unwrap();
    let plain = r.s.join("plain").display().to_string();
    // "" and "." are the cwd, this checkout's own tui folder, under `git -C`
    for (name, dir) in [("empty", ""), ("dot", "."), ("plain", plain.as_str())] {
        let want = Changes {
            notes: vec![Note::NotARepo],
            ..Changes::default()
        };
        assert_eq!(r.collector().collect(dir), want, "row {name}");
    }
    assert_eq!(r.starts(), 0);
}

#[test]
fn collecting_never_writes_the_last_seen_store() {
    let r = Rig::new("nowrite");
    let d = r.repo("r", true);
    collect(&mut r.collector(), &d);
    assert!(!r.store().exists(), "collect made the store");
    r.seen(&d, &git(&d, &["rev-parse", "HEAD"]), T0);
    let before = std::fs::read(r.store().join(repo_key(d.to_str().unwrap()))).unwrap();
    commit(&d, "two");
    r.at(T0 + 999);
    collect(&mut r.collector(), &d);
    let names = names(&r.store());
    assert_eq!(names, [OsString::from(repo_key(d.to_str().unwrap()))]);
    assert_eq!(std::fs::read(r.store().join(repo_key(d.to_str().unwrap()))).unwrap(), before);
}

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

/// tui/ in two commits, docs/ in one that writes two files there: tui/ first.
#[test]
fn folders_follow_the_commits_most_touched_first() {
    let r = Rig::new("folders");
    let d = seen_repo(&r);
    let a = commit_files(&d, "a", &["tui/src/a.rs"]);
    let b = commit_files(&d, "b", &["docs/a.md", "docs/b.md"]);
    let c = commit_files(&d, "c", &["tui/b.rs"]);
    let want = [
        format!("{} c", short(&c)),
        format!("{} b", short(&b)),
        format!("{} a", short(&a)),
        "in: tui/, docs/".to_string(),
        Note::NoGithubRemote.to_string(),
    ];
    assert_eq!(collect(&mut r.collector(), &d).lines(), want);
}

#[test]
fn a_root_file_is_named_as_it_is() {
    let r = Rig::new("folderroot");
    let d = seen_repo(&r);
    commit_files(&d, "readme", &["README.md"]);
    assert_eq!(folder_line(&collect(&mut r.collector(), &d)).as_deref(), Some("in: README.md"));
}

#[test]
fn a_folder_line_comes_only_with_listed_commits() {
    let r = Rig::new("folderseen");
    let d = r.repo("r", false);
    r.seen(&d, &commit_files(&d, "docs", &["docs/a.md"]), T0);
    assert_eq!(folder_line(&collect(&mut r.collector(), &d)), None, "nothing new");
    commit_files(&d, "tui", &["tui/a.rs"]);
    assert_eq!(folder_line(&collect(&mut r.collector(), &d)).as_deref(), Some("in: tui/"));
}

/// Three commits in old/, then CAP in new/: the line names new/ alone, after the
/// count, for the commits listed.
#[test]
fn only_the_listed_commits_folders_are_named_past_the_cap() {
    assert_eq!(CAP, 20);
    let r = Rig::new("foldercap");
    let d = seen_repo(&r);
    for i in 0..CAP + 3 {
        let f = if i < 3 { format!("old/{i}") } else { format!("new/{i}") };
        commit_files(&d, &format!("c{i}"), &[f.as_str()]);
    }
    let lines = collect(&mut r.collector(), &d).lines();
    let tail = [
        "and 3 more".to_string(),
        "in, for the 20 listed: new/".into(),
        Note::NoGithubRemote.to_string(),
    ];
    assert_eq!(lines[CAP..], tail, "{lines:?}");
}

#[test]
fn a_long_folder_list_is_cut_with_a_count() {
    let r = Rig::new("foldercut");
    let d = seen_repo(&r);
    commit_files(&d, "wide", &["a/1", "b/1", "c/1", "d/1", "e/1", "f/1", "g/1", "h/1", "i/1"]);
    let want = "in: a/, b/, c/, d/, e/, f/ and 3 more";
    assert_eq!(folder_line(&collect(&mut r.collector(), &d)).as_deref(), Some(want));
}

/// A move touches the folder it leaves too, whatever the repo's rename setting.
#[test]
fn a_move_names_the_folder_left_and_the_one_entered() {
    let r = Rig::new("foldermove");
    let d = r.repo("r", false);
    git(&d, &["config", "diff.renames", "true"]);
    r.seen(&d, &commit_files(&d, "x", &["docs/x.md"]), T0);
    // git mv makes no folder: the move's target must exist
    std::fs::create_dir_all(d.join("tui")).unwrap();
    git(&d, &["mv", "docs/x.md", "tui/x.md"]);
    commit(&d, "move");
    assert_eq!(folder_line(&collect(&mut r.collector(), &d)).as_deref(), Some("in: docs/, tui/"));
}

#[test]
fn folder_names_come_out_redacted_on_one_line() {
    let r = Rig::new("folderclean");
    let d = seen_repo(&r);
    commit_files(&d, "odd", &["sk-ant-MADEUPFAKEFAKE00/k", "new\nline/f"]);
    let want = "in: [hidden]/, new line/";
    assert_eq!(folder_line(&collect(&mut r.collector(), &d)).as_deref(), Some(want));
}

/// Nothing seen, so the newest commits, the root among them, in a repo whose
/// config hides a root commit's files from `git log`.
#[test]
fn the_root_commit_names_its_folders_whatever_log_show_root_says() {
    let r = Rig::new("foldershowroot");
    let d = r.s.join("r");
    std::fs::create_dir_all(&d).unwrap();
    git(&d, &["init", "-q", "-b", "main"]);
    git(&d, &["config", "log.showRoot", "false"]);
    commit_files(&d, "root", &["docs/a.md"]);
    assert_eq!(folder_line(&collect(&mut r.collector(), &d)).as_deref(), Some("in: docs/"));
}

/// The child half of the row below, in a process whose PATH starts with a git
/// that sleeps on `--name-only`: the folder call outlives the 2 s budget.
#[test]
fn folders_slow_child() {
    if std::env::var_os("CHANGES_FOLDERS_SLOW_CHILD").is_none() {
        return;
    }
    let r = Rig::new("folderslow");
    let d = seen_repo(&r);
    let two = commit_files(&d, "two", &["docs/a.md"]);
    let mut c = r.collector();
    c.git_budget = Duration::from_secs(2);
    let t = std::time::Instant::now();
    let got = collect(&mut c, &d);
    let took = t.elapsed();
    let want = [
        format!("{} two", short(&two)),
        "git: took too long, folders left out".to_string(),
        Note::NoGithubRemote.to_string(),
    ];
    assert_eq!(got.lines(), want);
    assert!(took < Duration::from_secs(10), "the collect took {took:?}");
    eprintln!("the-slow-folders-kept-the-commits");
}

/// A folder call past the budget costs its line and says so; the commits stay
/// and the collect keeps its time limit.
#[test]
fn a_slow_folder_listing_keeps_the_commits_inside_the_budget() {
    let s = Scratch::fresh(std::env::temp_dir().join(format!("cockpit-changes-slowgit-{}", std::process::id())));
    let path = std::env::var_os("PATH").unwrap_or_default();
    let real = std::env::split_paths(&path).map(|d| d.join("git")).find(|g| g.is_file());
    let real = real.expect("a git on PATH");
    let body = format!(
        "#!/bin/sh\nfor a; do [ \"$a\" = --name-only ] && exec sleep 20; done\nexec '{}' \"$@\"\n",
        real.display()
    );
    write_exec(&s.join("git"), &body);
    let first = std::iter::once(s.to_path_buf()).chain(std::env::split_paths(&path));
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "folders_slow_child", "--nocapture"])
        .env("PATH", std::env::join_paths(first).unwrap())
        .env("CHANGES_FOLDERS_SLOW_CHILD", "1")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}");
    assert!(said.lines().any(|l| l == "the-slow-folders-kept-the-commits"), "{said}");
}

// ---- the last-seen file ----

#[test]
fn mark_seen_writes_one_hash_named_file_mode_600_without_path_or_subject() {
    let r = Rig::new("file");
    let d = r.repo("r", false);
    let head = commit(&d, "subject-word-1000");
    r.seen(&d, &head, T0);
    let key = repo_key(d.to_str().unwrap());
    let names = names(&r.store());
    assert_eq!(names, [OsString::from(&key)]);
    let body = std::fs::read_to_string(r.store().join(&key)).unwrap();
    assert_eq!(body, format!("{head} {T0}\n"));
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!((mode(&r.store().join(&key)), mode(&r.store())), (0o600, 0o700));
}

#[test]
fn repo_key_is_fnv1a_of_the_canonical_path_never_the_path() {
    // no such path, so it is hashed as written; the value from an outside FNV-1a
    assert_eq!(repo_key("/sys/absent-1000/a"), "26794caa85a8f535");
    let r = Rig::new("key");
    let d = r.repo("r", false);
    std::os::unix::fs::symlink(&d, r.s.join("link")).unwrap();
    let key = repo_key(d.to_str().unwrap());
    assert_eq!(repo_key(r.s.join("link").to_str().unwrap()), key);
    assert!(key.len() == 16 && !key.contains('/'), "{key}");
}

#[test]
fn a_malformed_or_unreadable_last_seen_file_is_nothing_seen() {
    let r = Rig::new("malformed");
    let d = r.repo("r", false);
    let (key, head) = (repo_key(d.to_str().unwrap()), git(&d, &["rev-parse", "HEAD"]));
    let rows: [(&str, Vec<u8>); 7] = [
        ("empty", vec![]),
        ("no newline", format!("{head} 1").into()),
        ("short sha", b"abc123 1\n".to_vec()),
        ("extra field", format!("{head} 1 2\n").into()),
        ("negative time", format!("{head} -1\n").into()),
        ("upper case", format!("{} 1\n", head.to_uppercase()).into()),
        ("not utf-8", [head.as_bytes(), b" 1\xff\n"].concat()),
    ];
    for (name, bytes) in rows {
        r.private_store();
        std::fs::write(r.store().join(&key), bytes).unwrap();
        assert_eq!(read_seen(&r.store(), &key), None, "row {name}");
        assert_eq!(commits(&collect(&mut r.collector(), &d)).len(), 1, "row {name}");
    }
}

#[test]
fn a_last_seen_file_that_cannot_be_read_is_nothing_seen() {
    let r = Rig::new("unreadable");
    let d = r.repo("r", false);
    let key = repo_key(d.to_str().unwrap());
    r.seen(&d, &git(&d, &["rev-parse", "HEAD"]), T0);
    let none = std::fs::Permissions::from_mode(0o000);
    std::fs::set_permissions(r.store().join(&key), none).unwrap();
    // root reads a mode 000 file; then this row holds nothing
    let unreadable = std::fs::File::open(r.store().join(&key)).is_err();
    assert!(!unreadable || read_seen(&r.store(), &key).is_none());
    std::fs::remove_file(r.store().join(&key)).unwrap();
    std::fs::create_dir(r.store().join(&key)).unwrap();
    assert_eq!(read_seen(&r.store(), &key), None, "a folder in its place");
    assert_eq!(commits(&collect(&mut r.collector(), &d)).len(), 1);
}

#[test]
fn mark_seen_refuses_a_bad_head_or_key_by_name() {
    let r = Rig::new("refuse");
    let sha = "ab".repeat(20);
    let err = |k: &str, h: &str| mark_seen(&r.store(), k, h, T0).unwrap_err().to_string();
    assert!(
        err("0123456789abcdef", "HEAD").starts_with("head "),
        "{}",
        err("0123456789abcdef", "HEAD")
    );
    assert!(err("../../x", &sha).starts_with("key "), "{}", err("../../x", &sha));
    assert!(err("", &sha).starts_with("key "));
    assert!(!r.store().exists(), "a refused call made the store");
}

/// The child half of the row below.
#[test]
fn seen_dir_child() {
    if std::env::var_os("CHANGES_SEEN_DIR_CHILD").is_none() {
        return;
    }
    assert_eq!(seen_dir(), Some(PathBuf::from("/sys/absent-1000/cache/tmux-cockpit/panel/seen")));
    eprintln!("the-seen-dir-followed-xdg");
}

#[test]
fn seen_dir_is_under_xdg_cache_home() {
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "seen_dir_child", "--nocapture"])
        .env("CHANGES_SEEN_DIR_CHILD", "1")
        .env("XDG_CACHE_HOME", "/sys/absent-1000/cache")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && said.lines().any(|l| l == "the-seen-dir-followed-xdg"),
        "{said}"
    );
}

#[test]
fn utc_gives_known_instants() {
    assert_eq!(utc(0), "1970-01-01T00:00:00Z");
    assert_eq!(utc(951_782_400), "2000-02-29T00:00:00Z");
    assert_eq!(utc(T0), "2025-11-13T02:13:20Z");
    assert_eq!(utc(4_102_444_799), "2099-12-31T23:59:59Z");
}

// ---- gh ----

#[test]
fn a_gh_outside_the_rig_and_ahead_of_it_is_named() {
    let r = Rig::new("walk");
    let out = r.s.join("out");
    std::fs::create_dir_all(&out).unwrap();
    write_exec(&out.join("gh"), "#!/bin/sh\nexit 1\n");
    let ahead = std::env::join_paths([&out, &r.bin]).unwrap();
    assert_eq!(rigs_gh(&ahead, &r.s.join("rig")), Err(Some(out.join("gh"))));
    assert_eq!(rigs_gh(&r.path, &r.s.join("rig")), Ok(r.bin.join("gh")));
}

/// #977's walk shapes, for gh: an entry that climbs out of the rig, a link in
/// the rig to a gh outside, and a gh file this user may not execute.
#[test]
fn the_gh_walk_judges_a_climb_out_a_link_and_a_dead_file_as_a_spawn_would() {
    let r = Rig::new("walkrows");
    let (rig, out) = (r.s.join("rig"), r.s.join("out"));
    std::fs::create_dir_all(&out).unwrap();
    write_exec(&out.join("gh"), "#!/bin/sh\nexit 1\n");
    let (link, dead) = (rig.join("link"), rig.join("dead"));
    std::fs::create_dir_all(&link).unwrap();
    std::os::unix::fs::symlink(out.join("gh"), link.join("gh")).unwrap();
    std::fs::create_dir_all(&dead).unwrap();
    write_exec(&dead.join("gh"), "#!/bin/sh\nexit 1\n");
    std::fs::set_permissions(dead.join("gh"), std::fs::Permissions::from_mode(0o644)).unwrap();
    let rows = [
        ("climb out", vec![rig.join("../out")], Err(Some(rig.join("../out/gh")))),
        ("link out", vec![link.clone()], Err(Some(link.join("gh")))),
        ("not executable", vec![dead, r.bin.clone()], Ok(r.bin.join("gh"))),
    ];
    for (name, dirs, want) in rows {
        assert_eq!(rigs_gh(&std::env::join_paths(dirs).unwrap(), &rig), want, "row {name}");
    }
}

/// The child half of the row below: its cwd holds a `gh`, its PATH value
/// opens with an empty entry.
#[test]
fn gh_empty_entry_child() {
    let Some(rig) = std::env::var_os("CHANGES_GH_EMPTY_ENTRY") else {
        return;
    };
    let rig = PathBuf::from(rig);
    let mut p = OsString::from(":");
    p.push(rig.join("bin"));
    assert_eq!(rigs_gh(&p, &rig), Err(Some(PathBuf::from("./gh"))));
    eprintln!("the-empty-entry-was-the-cwd");
}

#[test]
fn an_empty_path_entry_is_the_cwd_for_gh_too() {
    let r = Rig::new("emptyentry");
    let cwd = r.s.join("cwd");
    std::fs::create_dir_all(&cwd).unwrap();
    write_exec(&cwd.join("gh"), "#!/bin/sh\nexit 1\n");
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "gh_empty_entry_child", "--nocapture"])
        .env("CHANGES_GH_EMPTY_ENTRY", r.s.join("rig"))
        .current_dir(cwd)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    let ran = said.lines().any(|l| l == "the-empty-entry-was-the-cwd");
    assert!(out.status.success() && ran, "{said}");
}

#[test]
#[should_panic(expected = "the first gh on PATH is Some(")]
fn assert_gh_is_the_rigs_names_a_gh_ahead_of_the_rigs() {
    let r = Rig::new("assertgh");
    let out = r.s.join("out");
    std::fs::create_dir_all(&out).unwrap();
    write_exec(&out.join("gh"), "#!/bin/sh\nexit 1\n");
    let ahead = std::env::join_paths([&out, &r.bin]).unwrap();
    assert_gh_is_the_rigs(&ahead, &r.s.join("rig"));
}

#[test]
fn the_spawn_finds_the_rigs_gh_first_on_the_path_it_sees() {
    let r = Rig::new("path");
    let d = r.repo("r", true);
    collect(&mut r.collector(), &d);
    let seen = std::fs::read_to_string(r.bin.join("gh.path")).unwrap();
    let seen = OsString::from(seen.trim_end_matches('\n'));
    assert_eq!(seen, r.path);
    assert_eq!(rigs_gh(&seen, &r.s.join("rig")), Ok(r.bin.join("gh")));
}

#[test]
fn pr_issue_and_ci_items_cite_their_numbers_newest_first() {
    let r = Rig::new("items");
    let d = r.repo("r", true);
    let pr = r#"[{"number":12,"title":"Older","updatedAt":"2026-11-13T09:00:00Z"},
        {"number":15,"title":"Newer","updatedAt":"2026-11-13T10:00:00Z"}]"#;
    r.answer("pr", pr);
    r.answer("issue", r#"[{"number":7,"title":"A bug","updatedAt":"2026-11-13T08:00:00Z"}]"#);
    let run = r#"[{"databaseId":123456789,"workflowName":"ci","status":"completed","#;
    r.answer("run", &format!(r#"{run}"conclusion":"success"}}]"#));
    let got = collect(&mut r.collector(), &d);
    let want = [
        (Kind::Pr, "#15", "Newer"),
        (Kind::Pr, "#12", "Older"),
        (Kind::Issue, "#7", "A bug"),
        (Kind::Ci, "123456789", "ci: success"),
    ];
    assert_eq!(github(&got), want.map(|(k, c, t)| (k, c.to_string(), t.to_string())));
    assert_eq!((r.starts(), got.notes), (3, vec![]));
}

#[test]
fn gh_is_asked_for_the_repo_its_branch_and_the_time_since_last_seen() {
    let r = Rig::new("argv");
    let d = r.repo("r", true);
    r.seen(&d, &git(&d, &["rev-parse", "HEAD"]), T0);
    collect(&mut r.collector(), &d);
    let argv = std::fs::read_to_string(r.bin.join("gh.argv")).unwrap();
    let mut argv: Vec<&str> = argv.lines().collect();
    argv.sort();
    let search = "--search updated:>=2025-11-13T02:13:20Z sort:updated-desc";
    let tail = "--json number,title,updatedAt -R github.com/o/r";
    let list = |w| format!("{w} list --state all --limit 100 {search} {tail}");
    let fields = "databaseId,workflowName,status,conclusion";
    let run = format!("run list --branch main --limit 1 --json {fields} -R github.com/o/r");
    assert_eq!(argv, [list("issue").as_str(), list("pr").as_str(), &run]);
}

#[test]
fn uncited_prs_issues_and_runs_are_dropped() {
    let r = Rig::new("uncited");
    let d = r.repo("r", true);
    let pr = r#"[{"title":"no number"},{"number":0,"title":"zero"},
        {"number":"9","title":"a string"},
        {"number":5,"title":"kept"}]"#;
    r.answer("pr", pr);
    r.answer("issue", r#"[{"number":-3,"title":"negative"},{"number":1.5,"title":"a fraction"}]"#);
    r.answer("run", r#"[{"workflowName":"ci","status":"queued"}]"#);
    let got = collect(&mut r.collector(), &d);
    assert_eq!(github(&got), [(Kind::Pr, "#5".to_string(), "kept".to_string())]);
}

#[test]
fn gh_lists_past_the_cap_are_counted() {
    let r = Rig::new("ghcap");
    let d = r.repo("r", true);
    let rows = |n: usize| {
        (1..=n)
            .map(|i| format!(r#"{{"number":{i},"title":"t{i}"}}"#))
            .collect::<Vec<_>>()
            .join(",")
    };
    r.answer("pr", &format!("[{}]", rows(CAP + 5)));
    r.answer("issue", &format!("[{}]", rows(100)));
    let got = collect(&mut r.collector(), &d);
    assert_eq!(of(&got, &[Kind::Pr]).len(), CAP);
    assert_eq!(got.more, [(Kind::Pr, More::Exactly(5)), (Kind::Issue, More::AtLeast(80))]);
}

#[test]
fn a_pr_title_with_a_bidi_control_or_a_secret_comes_out_clean() {
    let r = Rig::new("title");
    let d = r.repo("r", true);
    // the JSON escape, so this file holds no bidi control itself
    let pr = r#"[{"number":3,"title":"fix \u202Etxt.exe"},
        {"number":4,"title":"leak ghp_MADEUPFAKEFAKEFAKEFAKE00 here"}]"#;
    r.answer("pr", pr);
    let got = collect(&mut r.collector(), &d);
    let texts: Vec<String> = github(&got).into_iter().map(|(_, _, t)| t).collect();
    assert_eq!(texts, ["fix txt.exe", "leak [hidden] here"]);
}

#[test]
fn the_floor_keeps_a_refresh_for_60_seconds() {
    assert_eq!(REFRESH_SECS, 60);
    let r = Rig::new("floor");
    let d = r.repo("r", true);
    r.answer("pr", r#"[{"number":1,"title":"one"}]"#);
    let mut c = r.collector();
    let first = collect(&mut c, &d);
    r.at(T0 + 59);
    assert_eq!((collect(&mut c, &d), r.starts()), (first, 3));
    r.at(T0 + 60);
    collect(&mut c, &d);
    assert_eq!(r.starts(), 6);
}

#[test]
fn a_new_last_seen_inside_the_floor_gives_the_floor_note() {
    let r = Rig::new("floornote");
    let d = r.repo("r", true);
    r.answer("pr", r#"[{"number":1,"title":"one"}]"#);
    let mut c = r.collector();
    collect(&mut c, &d);
    r.seen(&d, &git(&d, &["rev-parse", "HEAD"]), T0 + 1);
    r.at(T0 + 10);
    let got = collect(&mut c, &d);
    assert_eq!(
        (github(&got), got.notes, r.starts()),
        (vec![], vec![Note::Floor { again_in: 50 }], 3)
    );
}

#[test]
fn the_30_searches_a_minute_hold_across_repos() {
    assert_eq!(SEARCHES_PER_MINUTE, 30);
    let r = Rig::new("searches");
    let mut c = r.collector();
    for i in 0..15 {
        collect(&mut c, &r.repo(&format!("r{i}"), true));
    }
    assert_eq!(r.starts(), 45);
    let last = r.repo("r15", true);
    assert_eq!(collect(&mut c, &last).notes, [Note::SearchLimit { again_in: 60 }]);
    assert_eq!(r.starts(), 45);
    r.at(T0 + 60);
    assert_eq!((collect(&mut c, &last).notes, r.starts()), (vec![], 48));
}

#[test]
fn an_origin_off_github_starts_no_gh() {
    let r = Rig::new("offgh");
    let none = r.repo("none", false);
    let lab = r.repo("lab", false);
    git(&lab, &["remote", "add", "origin", "https://gitlab.com/o/lab.git"]);
    for d in [none, lab] {
        assert_eq!(collect(&mut r.collector(), &d).notes, [Note::NoGithubRemote]);
    }
    assert_eq!(r.starts(), 0);
}

#[test]
fn github_repo_reads_https_ssh_and_scp_forms_only_for_github() {
    let rows = [
        ("https", "https://github.com/o/r.git", Some("o/r")),
        ("no .git", "https://github.com/o/r", Some("o/r")),
        ("ssh", "ssh://git@github.com/o-1/r.x.git", Some("o-1/r.x")),
        ("scp", "git@github.com:o/r.git\n", Some("o/r")),
        ("other host", "https://gitlab.com/o/r.git", None),
        ("deeper", "https://github.com/o/r/x", None),
        ("dot dot", "https://github.com/../r", None),
        ("a flag", "git@github.com:-o/r", None),
        ("empty", "", None),
    ];
    for (name, url, want) in rows {
        assert_eq!(github_repo(url).as_deref(), want, "row {name}");
    }
}

// ---- failing closed ----

/// The gh failures, each with the one note it leaves: a stand-in body, or
/// `None` for no gh on PATH at all.
fn failures() -> [(&'static str, Option<&'static str>, Note); 6] {
    [
        ("no gh", None, Note::NoGh),
        (
            "not logged in",
            Some("#!/bin/sh\necho 'To get started with GitHub CLI' >&2\nexit 4\n"),
            Note::NotLoggedIn,
        ),
        ("silent", Some("#!/bin/sh\nexit 0\n"), Note::GhSilent),
        ("not json", Some("#!/bin/sh\necho hello\n"), Note::GhUnreadable),
        ("wrong json", Some("#!/bin/sh\necho '{\"message\":\"x\"}'\n"), Note::GhUnreadable),
        ("failed", Some("#!/bin/sh\nexit 1\n"), Note::GhFailed),
    ]
}

/// What `body` (or no gh) leaves; the commits still listed.
fn failed_with(tag: &str, body: Option<&str>) -> Changes {
    let r = Rig::with(tag, body.unwrap_or(GH));
    let d = r.repo("r", true);
    let mut gh = r.gh();
    if body.is_none() {
        let empty = r.s.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        assert_eq!(rigs_gh(empty.as_os_str(), &r.s), Err(None), "a gh on the empty PATH");
        gh = Gh {
            program: "gh".into(),
            path: Some(empty.into_os_string()),
            ..gh
        };
    }
    let mut c = Collector::new(gh, Some(r.store()), Box::new(|| T0));
    collect(&mut c, &d)
}

#[test]
fn each_gh_failure_leaves_one_note_no_items_and_the_commits() {
    for (name, body, note) in failures() {
        let got = failed_with(&name.replace(' ', "-"), body);
        assert_eq!((github(&got), got.notes.clone()), (vec![], vec![note]), "row {name}");
        assert_eq!(commits(&got).len(), 1, "row {name}");
    }
}

/// A gh that answers in no budget a row sets and leaves a child in its group.
/// A line in `gh.done` says its own wait ended, which a killed shell never says.
const HANGS: &str = "#!/bin/sh\nsleep 20 &\necho $! >> \"$0.kids\"\nwait\necho x >> \"$0.done\"\n";

/// `pid` is gone or a zombie, polled at most 2000 times.
fn dies(pid: &str) -> bool {
    let gone = || match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => stat.rsplit(") ").next().is_some_and(|t| t.starts_with('Z')),
        Err(_) => true,
    };
    for _ in 0..2000 {
        if gone() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    false
}

#[test]
fn a_gh_past_its_budget_is_killed_with_its_group() {
    let r = Rig::with("hang", HANGS);
    let d = r.repo("r", true);
    let gh = Gh {
        budget: Duration::from_millis(300),
        ..r.gh()
    };
    let got = collect(&mut Collector::new(gh, Some(r.store()), Box::new(|| T0)), &d);
    assert_eq!((github(&got), got.notes.clone()), (vec![], vec![Note::GhTimedOut]));
    let kids = std::fs::read_to_string(r.bin.join("gh.kids")).unwrap();
    let alive: Vec<&str> = kids.lines().filter(|p| !dies(p)).collect();
    for p in &alive {
        // only a sleep this row started, checked by name before the kill
        if std::fs::read_to_string(format!("/proc/{p}/comm")).is_ok_and(|c| c.trim() == "sleep") {
            let _ = Command::new("kill").arg(p).status();
        }
    }
    assert_eq!((kids.lines().count(), alive), (3, vec![]));
    assert!(!r.bin.join("gh.done").exists(), "a gh shell outlived its budget");
}

/// The child half of the row below: every failure, the hang included, then a marker.
#[test]
fn quiet_child() {
    if std::env::var_os("CHANGES_QUIET_CHILD").is_none() {
        return;
    }
    for (name, body, _) in failures() {
        failed_with(&format!("quiet-{}", name.replace(' ', "-")), body);
    }
    let r = Rig::with("quiet-hang", HANGS);
    let d = r.repo("r", true);
    let gh = Gh {
        budget: Duration::from_millis(300),
        ..r.gh()
    };
    Collector::new(gh, Some(r.store()), Box::new(|| T0)).collect(d.to_str().unwrap());
    eprintln!("the-failures-were-quiet");
}

#[test]
fn no_failure_prints_a_line() {
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "quiet_child", "--nocapture"])
        .env("CHANGES_QUIET_CHILD", "1")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}");
    assert_eq!(said.lines().collect::<Vec<_>>(), ["the-failures-were-quiet"]);
}

// ---- review fixes: a branch switch is no rewrite ----

#[test]
fn a_last_seen_sha_on_another_branch_is_no_rewrite_after_a_checkout() {
    let r = Rig::new("switch");
    let d = r.repo("r", false);
    git(&d, &["checkout", "-q", "-b", "feat"]);
    r.seen(&d, &commit(&d, "on feat"), T0);
    git(&d, &["checkout", "-q", "main"]);
    let main = commit(&d, "on main");
    let got = collect(&mut r.collector(), &d);
    let want = [(Kind::Commit, short(&main), "on main".to_string())];
    assert_eq!(of(&got, &[Kind::Rewritten, Kind::Commit]), want);
    // a HEAD on another line is listed, never counted as moved back (#2267)
    assert_eq!(got.notes, vec![Note::NoGithubRemote]);
}

#[test]
fn a_last_seen_tip_after_checking_out_its_parent_is_no_rewrite() {
    let r = Rig::new("parent");
    let d = r.repo("r", false);
    let tip = commit(&d, "two");
    r.seen(&d, &tip, T0);
    git(&d, &["checkout", "-q", "--detach", "HEAD~1"]);
    let got = collect(&mut r.collector(), &d);
    let back = format!("HEAD moved back 1 commit from {}", short(&tip));
    let lines = got.lines();
    assert_eq!((got.items.len(), lines), (0, vec![back, Note::NoGithubRemote.to_string()]));
}

/// #2267: HEAD two commits behind the last-seen tip, which its branch still
/// holds, lists no commit and says how far it went back, in one line.
#[test]
fn a_head_moved_back_two_commits_says_so_with_the_last_seen_sha() {
    let r = Rig::new("back2");
    let d = r.repo("r", false);
    commit(&d, "one");
    let tip = commit(&d, "two");
    r.seen(&d, &tip, T0);
    git(&d, &["checkout", "-q", "--detach", "HEAD~2"]);
    let got = collect(&mut r.collector(), &d);
    let want = format!("HEAD moved back 2 commits from {}", short(&tip));
    let lines = got.lines();
    assert_eq!((got.items.len(), lines), (0, vec![want, Note::NoGithubRemote.to_string()]));
}

/// The child half of the timeout rows below, in a process whose PATH starts
/// with [`BACK_GIT`] in mode `count` or `ancestor` (#2267).
#[test]
fn moved_back_slow_child() {
    let Some(mode) = std::env::var_os("CHANGES_BACK_SLOW").filter(|m| m != "fails") else {
        return;
    };
    let from = std::env::var_os("CHANGES_BACK_FROM").expect("CHANGES_BACK_FROM");
    let r = Rig::new(&format!("backslow-{}", mode.to_string_lossy()));
    let d = r.repo("r", false);
    let tip = commit(&d, "two");
    r.seen(&d, &tip, T0);
    std::fs::write(&from, &tip).unwrap();
    git(&d, &["checkout", "-q", "--detach", "HEAD~1"]);
    let mut c = r.collector();
    c.git_budget = Duration::from_secs(2);
    let t = std::time::Instant::now();
    let got = collect(&mut c, &d);
    let took = t.elapsed();
    // one git note, no moved-back line, no item, and last-seen stays put
    assert_eq!(got.notes, vec![Note::GitTimedOut, Note::NoGithubRemote]);
    match mode.to_str() {
        Some("count") => hit_only(&from, "rev-list --count", None),
        _ => hit_only(&from, "merge-base --is-ancestor", Some(tip.as_str())),
    }
    assert_eq!(got.items.len(), 0);
    assert_eq!(mark_at(&got, T0 + 60), None);
    assert!(took < Duration::from_secs(10), "the collect took {took:?}");
    eprintln!("the-slow-move-back-left-the-git-note");
}

/// The child half of the exit-128 row below: a HEAD on another line than the
/// last-seen sha, under [`BACK_GIT`] in mode `fails` (#2267).
#[test]
fn moved_back_fails_child() {
    if std::env::var_os("CHANGES_BACK_SLOW").is_none_or(|m| m != "fails") {
        return;
    }
    let from = std::env::var_os("CHANGES_BACK_FROM").expect("CHANGES_BACK_FROM");
    let r = Rig::new("backfails");
    let d = r.repo("r", false);
    git(&d, &["checkout", "-q", "-b", "feat"]);
    let feat = commit(&d, "on feat");
    r.seen(&d, &feat, T0);
    std::fs::write(&from, &feat).unwrap();
    git(&d, &["checkout", "-q", "main"]);
    commit(&d, "on main");
    let got = collect(&mut r.collector(), &d);
    // a failed check is no answer: nothing listed or counted, the failed-git
    // note, and last-seen stays (#2271)
    let notes: Vec<String> = got.notes.iter().map(Note::to_string).collect();
    let want = vec![GIT_FAILED.to_string(), Note::NoGithubRemote.to_string()];
    assert_eq!((got.items.len(), notes), (0, want));
    assert_eq!(mark_at(&got, T0 + 60), None);
    hit_only(&from, "merge-base --is-ancestor", Some(feat.as_str()));
    eprintln!("the-failed-check-listed-nothing");
}

/// A git that, by CHANGES_BACK_SLOW, sleeps on moved_back's rev-list --count
/// (`count`), or sleeps on (`ancestor`) or exits 128 from (`fails`) its
/// merge-base --is-ancestor: the one whose last word is the last-seen sha,
/// which the child writes to CHANGES_BACK_FROM. Or it exits 128 from one call
/// of commits() (#2271): the first is-ancestor check, whose last word is HEAD
/// (`first`), for-each-ref (`refs`), the log (`log`), a rev-list --count
/// (`total`, `backcount`) or the folder call (`folders`), or exits 128
/// from (`catfail`, saying so on stderr) or sleeps on (`catslow`) the
/// cat-file -e that asks whether git has the sha. For #2275 it sleeps on
/// (`totalslow`), exits 128 from (`lowtotal`, below the cap) or answers `x`
/// to (`totaljunk`, `backjunk`) a rev-list --count, and exits 128 from
/// (`head128`) or answers `x` to (`headjunk`) rev-parse --verify. For #2277 it exits 1
/// from rev-parse --verify (`head1`), as a repo with no commit does. Each call it sleeps on or
/// fails it logs, one a line, to CHANGES_BACK_FROM.hit, so a row can tell its
/// own call from an earlier one that ran out of time (review-2269). Then the
/// real git at `{}`.
const BACK_GIT: &str = "#!/bin/sh\n\
     for a; do last=$a; done\n\
     from=$(cat \"$CHANGES_BACK_FROM\" 2>/dev/null)\n\
     hit() { printf '%s\\n' \"$*\" >> \"$CHANGES_BACK_FROM.hit\"; }\n\
     for a; do\n\
     \x20 case \"$CHANGES_BACK_SLOW $a\" in\n\
     \x20 'count --count'|'catslow cat-file'|'totalslow --count') hit \"$@\"; exec sleep 20 ;;\n\
     \x20 'ancestor --is-ancestor') [ \"$last\" = \"$from\" ] && hit \"$@\" && exec sleep 20 ;;\n\
     \x20 'fails --is-ancestor') [ \"$last\" = \"$from\" ] && hit \"$@\" && exit 128 ;;\n\
     \x20 'first --is-ancestor') [ \"$last\" != \"$from\" ] && hit \"$@\" && exit 128 ;;\n\
     \x20 'refs for-each-ref'|'log --format=%H%x1f%s'|'total --count'|'backcount --count'|'folders --name-only') hit \"$@\"; exit 128 ;;\n\
     \x20 'lowtotal --count'|'head128 --verify') hit \"$@\"; exit 128 ;;\n\
     \x20 'head1 --verify') hit \"$@\"; exit 1 ;;\n\
     \x20 'totaljunk --count'|'backjunk --count'|'headjunk --verify') hit \"$@\"; echo x; exit 0 ;;\n\
     \x20 'catfail cat-file') hit \"$@\"; echo 'fatal: stand-in' >&2; exit 128 ;;\n\
     \x20 esac\n\
     done\n\
     exec '{}' \"$@\"\n";

/// Wants [`BACK_GIT`] to have slept on or failed one call only: the one
/// holding `call`, ending in the word `last` when given (review-2269).
fn hit_only(from: &std::ffi::OsStr, call: &str, last: Option<&str>) {
    let log = std::fs::read_to_string(format!("{}.hit", from.to_string_lossy())).unwrap_or_default();
    let hits: Vec<&str> = log.lines().collect();
    let ends = |h: &str| last.is_none_or(|l| h.ends_with(&format!(" {l}")));
    let ok = hits.len() == 1 && hits[0].contains(call) && ends(hits[0]);
    assert!(ok, "the stand-in hit {hits:?}, want one {call} ending in {last:?}");
}

/// Runs `child` under [`BACK_GIT`] in `mode` and wants its `marker` line.
fn moved_back_under(mode: &str, child: &str, marker: &str) {
    let tag = format!("cockpit-changes-backslow-{mode}-{}", std::process::id());
    let s = Scratch::fresh(std::env::temp_dir().join(tag));
    let path = std::env::var_os("PATH").unwrap_or_default();
    let real = std::env::split_paths(&path).map(|d| d.join("git")).find(|g| g.is_file());
    let real = real.expect("a git on PATH");
    write_exec(&s.join("git"), &BACK_GIT.replace("{}", &real.display().to_string()));
    let first = std::iter::once(s.to_path_buf()).chain(std::env::split_paths(&path));
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", child, "--nocapture"])
        .env("PATH", std::env::join_paths(first).unwrap())
        .env("CHANGES_BACK_SLOW", mode)
        .env("CHANGES_BACK_FROM", s.join("from"))
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}");
    assert!(said.lines().any(|l| l == marker), "{said}");
}

fn moved_back_slow(mode: &str) {
    moved_back_under(mode, "moved_back_slow_child", "the-slow-move-back-left-the-git-note");
}

/// #2267: the count of a moved-back HEAD past the git budget leaves the line
/// out and says git took too long.
#[test]
fn a_moved_back_count_past_the_budget_leaves_the_git_note() {
    moved_back_slow("count");
}

/// #2267: the moved-back check itself past the git budget ends the listing
/// with one git note, never a second from a log run after the budget.
#[test]
fn a_moved_back_check_past_the_budget_leaves_one_git_note() {
    moved_back_slow("ancestor");
}

/// #2267: the moved-back check failing (exit 128) is no answer, so a HEAD on
/// another line is not listed as if git had said it diverged. #2271: the
/// list says git failed.
#[test]
fn a_moved_back_check_that_fails_lists_nothing() {
    moved_back_under("fails", "moved_back_fails_child", "the-failed-check-listed-nothing");
}

/// The note a failed git call leaves, as the list shows it (#2271).
const GIT_FAILED: &str = "git: failed, commits left out";

/// The note a repo with no GitHub remote leaves.
const GITHUB_NONE: &str = "GitHub: origin is not a github.com repo, left out";

/// The child half of the failed-call rows below (#2271): the fixture each
/// [`BACK_GIT`] mode needs, a failed call in it, and what the list says.
#[test]
fn git_fails_child() {
    let Some(mode) = std::env::var_os("CHANGES_BACK_SLOW") else {
        return;
    };
    let mode = mode.to_string_lossy().into_owned();
    let modes = ["first", "refs", "log", "total", "folders", "backcount", "catfail", "catslow"];
    let more = ["totalslow", "totaljunk", "lowtotal", "head128", "headjunk", "backjunk", "head1"];
    if !modes.contains(&mode.as_str()) && !more.contains(&mode.as_str()) {
        return;
    }
    let from = std::env::var_os("CHANGES_BACK_FROM").expect("CHANGES_BACK_FROM");
    let r = Rig::new(&format!("gitfails-{mode}"));
    let d = r.repo("r", false);
    let seen = match mode.as_str() {
        // HEAD on another line than the last-seen sha
        "refs" => {
            git(&d, &["checkout", "-q", "-b", "feat"]);
            let feat = commit(&d, "on feat");
            git(&d, &["checkout", "-q", "main"]);
            commit(&d, "on main");
            feat
        }
        // HEAD one behind the last-seen tip
        "backcount" | "backjunk" => {
            let tip = commit(&d, "two");
            git(&d, &["checkout", "-q", "--detach", "HEAD~1"]);
            tip
        }
        // a last-seen sha git does not have: the first check fails, cat-file asks
        "catfail" | "catslow" => "ab".repeat(20),
        // HEAD ahead: past the cap for the count, one commit with a file else
        _ => {
            let seen = git(&d, &["rev-parse", "HEAD"]);
            let past = ["total", "totalslow", "totaljunk"].contains(&mode.as_str());
            let n = if past { CAP + 1 } else { 1 };
            for i in 0..n {
                commit_files(&d, &format!("c{i}"), &[&format!("docs/f{i}.md")]);
            }
            seen
        }
    };
    r.seen(&d, &seen, T0);
    std::fs::write(&from, &seen).unwrap();
    let head = git(&d, &["rev-parse", "HEAD"]);
    let mut c = r.collector();
    if mode == "catslow" || mode == "totalslow" {
        c.git_budget = Duration::from_secs(2);
    }
    let got = collect(&mut c, &d);
    let (items, note, mark) = match mode.as_str() {
        // the count past the cap leaves the mark free (#2275)
        "total" | "totaljunk" => (CAP, Some("git: failed, count left out"), Some(T0 + 60)),
        "totalslow" => (CAP, Some("git: took too long, count left out"), Some(T0 + 60)),
        "lowtotal" => (1, None, Some(T0 + 60)),
        "head1" => (0, None, None),
        "folders" => (1, Some("git: failed, folders left out"), Some(T0 + 60)),
        "catslow" => (0, Some("git: took too long, commits left out"), None),
        _ => (0, Some(GIT_FAILED), None),
    };
    let notes: Vec<String> = got.notes.iter().map(Note::to_string).collect();
    let want: Vec<String> = note.into_iter().chain([GITHUB_NONE]).map(str::to_string).collect();
    assert_eq!((got.items.len(), notes), (items, want), "{mode}");
    assert_eq!(mark_at(&got, T0 + 60), mark, "{mode}");
    if items == CAP {
        assert!(got.lines().contains(&"and 1 or more".to_string()), "{mode}: {:?}", got.lines());
    }
    if mode.starts_with("head") {
        // a HEAD git failed to read is no "no commit yet": the list is shown (#2275);
        // git's exit 1 is, and the list is not (#2277)
        assert_eq!(got.head, None, "{mode}");
        let shown = Looks::landed(r.collector(), got.clone()).shown().is_some();
        assert_eq!(shown, mode != "head1", "{mode}");
    }
    let (call, last) = match mode.as_str() {
        "first" => ("merge-base --is-ancestor", Some(head.as_str())),
        "refs" => ("for-each-ref", None),
        "log" => ("--format=%H%x1f%s", None),
        "folders" => ("--name-only", None),
        "catfail" | "catslow" => ("cat-file -e", Some(seen.as_str())),
        "head128" | "headjunk" | "head1" => ("rev-parse --verify -q HEAD", None),
        _ => ("rev-list --count", None),
    };
    hit_only(&from, call, last);
    eprintln!("the-failed-call-said-so");
}

fn git_fails(mode: &str) {
    moved_back_under(mode, "git_fails_child", "the-failed-call-said-so");
}

/// #2271: the first is-ancestor check exiting 128 for a sha git has lists
/// nothing and says git failed.
#[test]
fn a_failed_first_check_says_git_failed() {
    git_fails("first");
}

/// #2271: for-each-ref exiting 128 is no rewrite.
#[test]
fn a_failed_ref_search_says_git_failed_with_no_rewrite() {
    git_fails("refs");
}

/// #2271: a failed log lists nothing and says git failed.
#[test]
fn a_failed_log_says_git_failed() {
    git_fails("log");
}

/// #2271, #2275: a failed count past the cap keeps the commits shown with
/// `and 1 or more`, says the count failed, and leaves the mark free.
#[test]
fn a_failed_count_past_the_cap_says_so_and_leaves_the_mark_free() {
    git_fails("total");
}

/// #2275: a count past the cap that runs past the budget says so, and the
/// mark moves.
#[test]
fn a_slow_count_past_the_cap_says_so_and_leaves_the_mark_free() {
    git_fails("totalslow");
}

/// #2275: a count past the cap that exits 0 with no number says it failed.
#[test]
fn a_count_past_the_cap_with_no_number_says_it_failed() {
    git_fails("totaljunk");
}

/// #2275: below the cap the count's answer is not used, so its failure says
/// nothing.
#[test]
fn a_failed_count_below_the_cap_says_nothing() {
    git_fails("lowtotal");
}

/// #2275: rev-parse --verify -q HEAD exiting 128 is git failing, not a repo
/// with no commit: the note, and the list is shown.
#[test]
fn a_head_git_fails_to_read_says_git_failed() {
    git_fails("head128");
}

/// #2277, a green control: rev-parse --verify -q HEAD exiting 1 is a repo with no
/// commit yet, with no note, and the list is not shown.
#[test]
fn a_head_read_that_exits_1_is_no_commit_yet() {
    git_fails("head1");
}

/// #2275: rev-parse --verify -q HEAD answering no sha says git failed.
#[test]
fn a_head_read_that_is_no_sha_says_git_failed() {
    git_fails("headjunk");
}

/// #2275: a moved-back count that exits 0 with no number says git failed.
#[test]
fn a_moved_back_count_with_no_number_says_git_failed() {
    git_fails("backjunk");
}

/// #2271: a failed folder call keeps the commits, says so, and lets the list
/// be marked seen.
#[test]
fn a_failed_folder_call_says_so_and_keeps_the_commits() {
    git_fails("folders");
}

/// #2271: a moved-back count that fails leaves the line out and says git failed.
#[test]
fn a_failed_moved_back_count_says_git_failed() {
    git_fails("backcount");
}

/// #2271: cat-file -e failing with an error on stderr, after the first check
/// failed, is git failing: no rewrite item.
#[test]
fn a_cat_file_that_fails_says_git_failed() {
    git_fails("catfail");
}

/// #2271: cat-file -e past the budget leaves the git timeout note.
#[test]
fn a_cat_file_past_the_budget_leaves_the_git_note() {
    git_fails("catslow");
}

#[test]
fn a_last_seen_sha_dropped_with_its_branch_is_still_a_rewrite() {
    let r = Rig::new("dropped");
    let d = r.repo("r", false);
    git(&d, &["checkout", "-q", "-b", "feat"]);
    let gone = commit(&d, "on feat");
    r.seen(&d, &gone, T0);
    git(&d, &["checkout", "-q", "main"]);
    git(&d, &["branch", "-q", "-D", "feat"]);
    commit(&d, "on main");
    let got = collect(&mut r.collector(), &d);
    let want = [(Kind::Rewritten, short(&gone), utc_text(T0))];
    assert_eq!(of(&got, &[Kind::Rewritten, Kind::Commit]), want);
}

// ---- review fixes: the cut comes after redaction ----

/// A made-up key from char 180 to 208, across the 200-char cut.
#[test]
fn a_key_across_the_200_char_cut_comes_out_hidden() {
    let r = Rig::new("straddle");
    let d = r.repo("r", true);
    let lead = "a".repeat(179);
    let title = format!("{lead} ghp_MADEUPFAKEFAKEFAKEFAKE00 tail");
    r.answer("pr", &format!(r#"[{{"number":2,"title":"{title}"}}]"#));
    let got = collect(&mut r.collector(), &d);
    assert_eq!(github(&got)[0].2, format!("{lead} [hidden] tail"));
}

// ---- review fixes: the panel's own gh ----

/// Spawns nothing: it reads the fields the panel would start gh with.
#[test]
fn the_panels_gh_is_the_name_gh_found_by_path_within_its_budgets() {
    assert_eq!((GH_BUDGET, GIT_BUDGET), (Duration::from_secs(5), Duration::from_secs(1)));
    let gh = Gh::from_env();
    assert_eq!((gh.program, gh.path, gh.budget), (OsString::from("gh"), None, GH_BUDGET));
    let c = Collector::from_env();
    let want = (OsString::from("gh"), None, GIT_BUDGET, seen_dir());
    assert_eq!((c.gh.program, c.gh.path, c.git_budget, c.store), want);
}

// ---- review fixes: a FIFO at the last-seen path never blocks ----

/// [`read_seen`] on a thread, given 10 s. A deadlock guard, not a measure: past
/// it, a writer is opened to free the reader and the row fails.
fn read_unblocked(store: &Path, key: &str) -> Option<cockpit_tui::panel::changes::Seen> {
    let (tx, rx) = std::sync::mpsc::channel();
    let (s, k) = (store.to_path_buf(), key.to_string());
    let t = std::thread::spawn(move || tx.send(read_seen(&s, &k)).unwrap());
    let got = rx.recv_timeout(Duration::from_secs(10));
    if got.is_err() {
        use std::os::unix::fs::OpenOptionsExt;
        let w = std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(store.join(key));
        drop(w);
        t.join().unwrap();
        panic!("read_seen blocked on {key}");
    }
    got.unwrap()
}

#[test]
fn a_fifo_or_a_device_at_the_last_seen_path_is_nothing_seen() {
    let r = Rig::new("fifo");
    let key = "0123456789abcdef";
    r.private_store();
    let at = r.store().join(key);
    assert!(Command::new("mkfifo").arg(&at).status().unwrap().success());
    assert_eq!(read_unblocked(&r.store(), key), None, "a FIFO");
    {
        // A FIFO holding a record that parses, its writer gone and a reader keeping
        // it: only the file check tells it from a file (#1003).
        use std::os::unix::fs::OpenOptionsExt;
        let open = |w: bool| {
            let mut o = std::fs::OpenOptions::new();
            o.read(!w).write(w).custom_flags(libc::O_NONBLOCK).open(&at).unwrap()
        };
        let keep = open(false);
        let mut w = open(true);
        let record = format!("{} {T0}\n", "ab".repeat(20));
        std::io::Write::write_all(&mut w, record.as_bytes()).unwrap();
        drop(w);
        assert_eq!(read_unblocked(&r.store(), key), None, "a FIFO holding a record");
        drop(keep);
    }
    std::fs::remove_file(&at).unwrap();
    std::os::unix::fs::symlink("/dev/zero", &at).unwrap();
    assert_eq!(read_unblocked(&r.store(), key), None, "a device");
}

// ---- review fixes: a detached HEAD says why CI is missing ----

#[test]
fn a_detached_head_skips_ci_with_one_note() {
    let r = Rig::new("detached");
    let d = r.repo("r", true);
    git(&d, &["checkout", "-q", "--detach"]);
    let got = collect(&mut r.collector(), &d);
    assert_eq!((got.notes, r.starts()), (vec![Note::NoBranch], 2));
}

// ---- #1712: the store is a private folder, made or refused ----

/// #1712: mark_seen holds its folder to `store::own_leaf`. One it finds open to others is
/// refused with why and what to do, not tightened, and nothing is written in it.
#[test]
fn mark_seen_refuses_a_store_open_to_others() {
    let r = Rig::new("loose");
    let (key, head) = ("0123456789abcdef", "ab".repeat(20));
    std::fs::create_dir_all(r.store()).unwrap();
    std::fs::set_permissions(r.store(), std::fs::Permissions::from_mode(0o755)).unwrap();
    let got = mark_seen(&r.store(), key, &head, T0).map_err(|e| e.to_string());
    let why = format!("{} is not a private folder: it has mode 755: chmod 700 it", r.store().display());
    assert_eq!(got, Err(why));
    let mode = std::fs::metadata(r.store()).unwrap().permissions().mode() & 0o777;
    let left = std::fs::read_dir(r.store()).unwrap().count();
    assert_eq!((mode, left), (0o755, 0), "not tightened, and nothing written");
}

/// #1712: a seen folder that is a link is refused with why and what to do, and nothing is
/// written through it.
#[test]
fn mark_seen_refuses_a_store_that_is_a_link() {
    let r = Rig::new("linked");
    let (key, head) = ("0123456789abcdef", "ab".repeat(20));
    let real = r.store().with_file_name("real");
    std::fs::create_dir_all(&real).unwrap();
    std::os::unix::fs::symlink(&real, r.store()).unwrap();
    let got = mark_seen(&r.store(), key, &head, T0).map_err(|e| e.to_string());
    let why = format!(
        "{} is not a private folder: it is a symbolic link: remove it or pick another path",
        r.store().display()
    );
    assert_eq!(got, Err(why));
    assert_eq!(std::fs::read_dir(&real).unwrap().count(), 0, "nothing is written through the link");
}

// ---- #1934: the reader holds the seen folder to the writer's rule ----

/// #1934: read_seen holds its folder to `store::present_dir`, as mark_seen does. A store others
/// can enter reads as nothing seen, though it holds a mark that parses. The same folder at 0700
/// reads that mark, so the mode is what stops it.
#[test]
fn read_seen_takes_nothing_from_a_store_open_to_others() {
    let r = Rig::new("readwide");
    let key = "0123456789abcdef";
    std::fs::create_dir_all(r.store()).unwrap();
    std::fs::set_permissions(r.store(), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(r.store().join(key), format!("{} 1\n", "ab".repeat(20))).unwrap();
    assert_eq!(read_seen(&r.store(), key), None);
    std::fs::set_permissions(r.store(), std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(read_seen(&r.store(), key).is_some(), "the same mark in a private folder");
}

/// #1934: a store that is a link reads as nothing seen, though the folder it names holds a mark
/// that parses and is read through its own path. Another uid is tests/store.rs's `own_dir` row
/// with `me + 1`, the same rule.
#[test]
fn read_seen_takes_nothing_through_a_link() {
    let r = Rig::new("readlink");
    let key = "0123456789abcdef";
    let real = r.store().with_file_name("real");
    std::fs::create_dir_all(&real).unwrap();
    std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(real.join(key), format!("{} 1\n", "ab".repeat(20))).unwrap();
    std::os::unix::fs::symlink(&real, r.store()).unwrap();
    assert_eq!(read_seen(&r.store(), key), None);
    assert!(read_seen(&real, key).is_some(), "the same mark through the folder's own path");
}
