//! What the environment drives: the child's env, `Call::from_env`, overrides and
//! the capture. Env vars are process-global, so every test holds fake's environment lock.
mod fake;

use cockpit_tui::panel::request::{Effort, Profile};

use cockpit_tui::panel::request::{Call, Fail, Request};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::time::Duration;

struct Env {
    old: Vec<(&'static str, Option<String>)>,
    dir: PathBuf,
    held: fake::EnvHeld,
}

impl Env {
    /// `None` unsets the variable for the test. The dir's name holds a space, as a
    /// TMPDIR with one would give it, so a `$D` left unquoted in a fake's body
    /// fails the row that runs that fake (#757).
    fn new(tag: &str, vars: &[(&'static str, Option<String>)]) -> Env {
        let lock = fake::env_lock();
        let dir = std::env::temp_dir().join(format!("cockpit panel-env-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let old = vars.iter().map(|(k, _)| (*k, std::env::var(k).ok())).collect();
        for (k, v) in vars {
            // SAFETY: the lock is held for the guard's lifetime and every test here takes it.
            unsafe {
                match v {
                    Some(v) => fake::set_var(&lock, k, v.replace("$D", &dir.display().to_string())),
                    None => fake::remove_var(&lock, k),
                }
            }
        }
        Env { old, dir, held: lock }
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        for (k, v) in &self.old {
            // SAFETY: as above.
            unsafe {
                match v {
                    Some(v) => fake::set_var(&self.held, k, v),
                    None => fake::remove_var(&self.held, k),
                }
            }
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

// --- #429: the repo block goes only where the shell runs here ---

// --- #711: a write's prompt hash is of the text it loaded ---

// --- #853: the panel's calls start with telemetry, updates and error reports off ---

// --- #970: an ask's walk up for a `.git` stops at the user's HOME ---

// ---------------------------------------------------------------- CLAUDE_CONFIG_DIR (#1428)

/// The read-only profile's `--disallowedTools` word at `research`.
fn deny_word(research: bool) -> String {
    let a = Profile::read_only(PathBuf::from("/r"), research, 0.5, Duration::from_secs(300)).argv(Effort::Medium);
    let at = a.iter().position(|x| x == "--disallowedTools").expect("a deny list");
    a[at + 1].clone()
}

/// The `.credentials.json` rules of the read-only profile's `--disallowedTools` at
/// `research`, in their order there.
fn credential_denies(research: bool) -> Vec<String> {
    deny_word(research)
        .split(',')
        .filter(|r| r.contains(".credentials.json"))
        .map(String::from)
        .collect()
}

/// Claude Code keeps its credentials under CLAUDE_CONFIG_DIR when that is set. A
/// read-only call denies that file, and still the one under `~/.claude`: one box can
/// hold both dirs, and denying more fails closed.
#[test]
fn a_set_config_dir_denies_its_credentials_beside_homes() {
    let _e = Env::new("cfg-set", &[("CLAUDE_CONFIG_DIR", Some("/c/cfg".into()))]);
    for research in [false, true] {
        let want = ["Read(~/.claude/.credentials.json)", "Read(//c/cfg/.credentials.json)"];
        assert_eq!(credential_denies(research), want, "research {research}");
    }
}

// --- #1597: with no HOME and a relative XDG variable there is no XDG base folder ---

/// Claude Code's global config holds account ids, MCP servers that can carry tokens
/// and each project's last prompt (#1431). A set CLAUDE_CONFIG_DIR holds it as
/// `.claude.json` (`.claude-custom-oauth.json` under a custom OAuth URL), with a
/// `.claude.json.backup` an older Claude Code kept beside it, its copies in
/// `backups/` and the older `.config.json` that Claude Code 2.1.332 still reads in
/// its place, with its `.config.json.<x>` copies. A read-only call denies each
/// there, and still at its default place:
/// `~/.claude*.json*`, and the other two under `~/.claude`. `~/.claude/.claude*.json*`
/// is the global config of a claude run with CLAUDE_CONFIG_DIR=~/.claude, which the
/// panel's own environment need not share.
#[test]
fn a_set_config_dir_denies_its_global_config_beside_homes() {
    let _e = Env::new("cfg-global", &[("CLAUDE_CONFIG_DIR", Some("/c/cfg".into()))]);
    let want = [
        "Read(~/.claude*.json*)",
        "Read(~/.claude/.claude*.json*)",
        "Read(~/.claude/.config.json*)",
        "Read(~/.claude/backups/**)",
        "Read(//c/cfg/.claude*.json*)",
        "Read(//c/cfg/.config.json*)",
        "Read(//c/cfg/backups/**)",
    ];
    for research in [false, true] {
        let word = deny_word(research);
        let rules: Vec<&str> = word.split(',').collect();
        let missing: Vec<&str> = want.into_iter().filter(|r| !rules.contains(r)).collect();
        assert_eq!(missing, [] as [&str; 0], "research {research}: {word}");
    }
}

fn until(mut f: impl FnMut() -> bool) -> bool {
    for _ in 0..1000 {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

/// The line a read-only call answers with, CLAUDE_CONFIG_DIR set to the bytes
/// `dir`. The claude it would start does not exist, so a call that is not refused
/// answers with some other line.
fn config_dir_refusal(tag: &str, dir: &[u8]) -> String {
    let e = Env::new(tag, &[("CLAUDE_CONFIG_DIR", None)]);
    // SAFETY: the Env holds the lock for the row, and every test here takes it.
    unsafe { fake::set_var(&e.held, "CLAUDE_CONFIG_DIR", OsStr::from_bytes(dir)) };
    let call = Call {
        claude: e.dir.join("no-claude").display().to_string(),
        timeout: Duration::from_secs(30),
        dir: Some(e.dir.join("cache")),
        effort: Effort::Medium,
    };
    let p = Profile::read_only(PathBuf::from("/r"), false, 0.5, Duration::from_secs(300));
    let mut req = Request::spawn_with(&call, &p, "S", "p", "default");
    let mut got = None;
    assert!(
        until(|| {
            got = req.poll();
            got.is_some()
        }),
        "{tag}: no answer"
    );
    match got.unwrap() {
        Err(Fail::Failed(l)) => l,
        other => panic!("{tag}: {other:?}"),
    }
}

/// A set CLAUDE_CONFIG_DIR that no rule can name exactly refuses a read-only call
/// before claude starts, in a line naming the variable: a relative dir (a rule reads
/// it against the call's cwd), one not UTF-8 (the rules reach claude as text), or one
/// holding a glob character. A call without the rule would leave the credentials
/// readable with nothing said.
#[test]
fn a_config_dir_no_rule_can_name_refuses_a_read_only_call() {
    let cases: [(&str, &[u8], &str); 3] = [
        ("cfg-rel", b"rel/cfg", "is not an absolute path"),
        ("cfg-glob", b"/c/cfg[1]", "holds a glob character"),
        ("cfg-bytes", b"/c/\xffcfg", "is not UTF-8"),
    ];
    for (tag, dir, why) in cases {
        let line = config_dir_refusal(tag, dir);
        assert!(line.starts_with("CLAUDE_CONFIG_DIR ") && line.contains(why), "{tag}: {line}");
    }
}
