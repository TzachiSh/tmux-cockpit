//! What the environment drives: the child's env, `Call::from_env`, overrides and
//! the capture. Env vars are process-global, so every test holds fake's environment lock.
mod fake;

use cockpit_tui::panel::request::{Effort, Profile};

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
