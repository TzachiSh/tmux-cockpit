//! The data layer's caches, classifier and pane reads, driven through PATH
//! shims: no real tmux, no real ps, no clock assertion and no sleep. Every
//! fixture is a literal, so a failure names one behaviour and not the box.
mod fake;

use cockpit_tui::data::git_facts;
use fake::write_exec;

use std::path::PathBuf;

/// `vars` set under fake's lock, whose token this keeps, and put back when it drops.
struct Env<'a> {
    old: Vec<(&'static str, Option<String>)>,
    held: fake::Held<'a>,
}

impl<'a> Env<'a> {
    fn set(held: fake::Held<'a>, vars: &[(&'static str, String)]) -> Self {
        let old = vars.iter().map(|(k, _)| (*k, std::env::var(k).ok())).collect();
        for (k, v) in vars {
            // SAFETY: fake's environment lock is held for the whole lifetime of this guard.
            unsafe { fake::set_var(held.token(), k, v) };
        }
        Env { old, held }
    }
}

impl Drop for Env<'_> {
    fn drop(&mut self) {
        let held = self.held.token();
        for (k, v) in &self.old {
            // SAFETY: as above.
            unsafe {
                match v {
                    Some(v) => fake::set_var(held, k, v),
                    None => fake::remove_var(held, k),
                }
            }
        }
    }
}

// ---------------------------------------------- the right pane's view (#284)

/// A real repo under $TMPDIR, with fake's environment lock held so no Rig's git shim is
/// on PATH, and the box's own git config kept out.
struct Repo {
    dir: PathBuf,
    _env: Env<'static>,
}

impl Repo {
    fn new(tag: &str) -> Repo {
        let lock = fake::env_lock();
        let vars = [("GIT_CONFIG_GLOBAL", "/dev/null".into()), ("GIT_CONFIG_NOSYSTEM", "1".into())];
        let env = Env::set(fake::Held::Own(lock), &vars);
        let dir = std::env::temp_dir().join(format!("cockpit-tui-git-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let r = Repo { dir, _env: env };
        r.git(&["init", "-q", "-b", "main", "."]);
        r.write("f", "a\n");
        r.git(&["add", "-A"]);
        r.git(&["-c", "user.name=t", "-c", "user.email=t@e", "commit", "-q", "-m", "init"]);
        r
    }

    /// git with TERM at its default and unblocked: the planted process filter is
    /// ended by a TERM from git, and with TERM ignored its `cat` and this git wait
    /// on each other for good (#1075). [`KEEPS_TERM`] set skips the reset.
    fn git(&self, args: &[&str]) -> std::process::Output {
        let mut c = std::process::Command::new("git");
        if std::env::var_os(KEEPS_TERM).is_none() {
            fake::at_default(&mut c, &[libc::SIGTERM]);
        }
        c.arg("-C").arg(&self.dir).args(args).output().unwrap()
    }

    fn write(&self, name: &str, body: &str) {
        std::fs::write(self.dir.join(name), body).unwrap();
    }

    fn path(&self) -> String {
        self.dir.display().to_string()
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The agent owns its repo's config, and the board runs git in it: a planted
/// fsmonitor hook or filter driver must never run.
#[test]
fn planted_git_config_never_runs() {
    let r = Repo::new("plant");
    let marker = r.dir.join("../cockpit-tui-pwned-".to_string() + &std::process::id().to_string());
    let m = marker.display().to_string();
    let plant = |name: &str| {
        let p = r.dir.join(".git").join(name);
        write_exec(&p, &format!("#!/bin/sh\necho {name} >> '{m}'\ncat \"${{1:--}}\"\n"));
        p.display().to_string()
    };
    r.write("t", "a\n");
    r.write("g", "a\n");
    r.git(&["add", "t", "g"]);
    r.git(&["-c", "user.name=t", "-c", "user.email=t@e", "commit", "-q", "-m", "t"]);
    r.git(&["config", "core.fsmonitor", &plant("fsmonitor")]);
    r.git(&["config", "filter.evil.clean", &plant("filter")]);
    r.git(&["config", "filter.evil.required", "true"]);
    r.git(&["config", "filter.proc.process", &plant("process")]);
    r.git(&["config", "diff.evil.textconv", &plant("textconv")]);
    r.git(&["config", "diff.external", &plant("external")]);
    r.write(".gitattributes", "f filter=evil\nt filter=proc\ng diff=evil\n");
    r.write("f", "a\nb\n");
    r.write("g", "b\n");
    // a tracked file touched but not changed: only a re-hash can tell, and it runs t's filter
    let touch = |secs: u64| {
        let t = std::time::SystemTime::now() + std::time::Duration::from_secs(secs);
        std::fs::File::options()
            .write(true)
            .open(r.dir.join("t"))
            .unwrap()
            .set_modified(t)
            .unwrap();
    };
    touch(100);

    // the control: plain git runs every plant, so each one is live
    r.git(&["ls-files", "-m"]);
    r.git(&["diff", "--numstat", "HEAD"]);
    // g alone: a patch of f would die in its required filter before reaching g
    r.git(&["diff", "HEAD", "--", "g"]);
    r.git(&["diff", "--no-ext-diff", "HEAD", "--", "g"]);
    let ran = std::fs::read_to_string(&marker).unwrap_or_default();
    for p in ["fsmonitor", "filter", "process", "textconv", "external"] {
        assert!(ran.contains(p), "the {p} plant never fired: {ran:?}");
    }
    std::fs::remove_file(&marker).unwrap();
    touch(200); // the control's diff may have refreshed the real index

    let (_, pm, _) = git_facts(&r.path());
    // #454: tracked lines only; the untracked file is `?1 new`
    assert_eq!(diffstat(&[&r.path()]).0, "2\t1\t1\t+2 -1  ?1 new\n");
    assert!(
        !marker.exists(),
        "a fetch ran planted config: {:?}",
        std::fs::read_to_string(&marker)
    );
    // f gains a line, g changes one, and the untracked .gitattributes is the one new
    // file, its lines no longer counted (#454)
    assert_eq!(pm, "+2 -1  ?1 new", "the hardened diff still measures the tree");
}

/// Set by [`forced_child`] alone, for the child of
/// [`a_forced_hang_of_the_planted_filter_is_ended_once_it_forms`], so that its git keeps
/// the ignored TERM it was handed and hangs, and for #1206's row, whose child runs no
/// git. A reader must not copy it into a row that means to pass (#1075).
const KEEPS_TERM: &str = "COCKPIT_TEST_GIT_KEEPS_TERM";

fn diffstat(args: &[&str]) -> (String, i32) {
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_cockpit-tui"))
        .arg("diffstat")
        .args(args)
        .output()
        .unwrap();
    (String::from_utf8_lossy(&o.stdout).into_owned(), o.status.code().unwrap_or(-1))
}

// --- ended agents (#301) -----------------------------------------------------

// --- the prompt time past the 256 KB tail (#337) -----------------------------

// ------------------------------------------- model and context on the card (#1330 A2)

// ---------------------------------------------------- the allowance on the card (#1600)

// ------------------------------------------------ warning lines and the weekly pace (#1602)
//
// The board reads @cockpit_warn_5h and @cockpit_warn_7d at the first reading it parses. Each
// thread keeps each of them once its read answered (#1709), so a test that sets them holds one rig
// and fetches on its own thread.

// ------------------------------------------------ the account a pane runs under (#1601)
//
// The accounts are the config folders under HOME (#1814): `.claude` is `main`, each
// `.claude-<name>` is `<name>`. A tile names one only when there are two or more to tell apart.

// ------------------------------------------------ a pane's own name before its title (#1409)

// ------------------------------------------------ a hook count that is not a count (#2029)
