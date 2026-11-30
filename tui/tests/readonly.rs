//! COCKPIT_READONLY must silence every write to a tmux server, the board's wake
//! channel included: a probe run without it once left a dead `@cockpit_tui_pid`
//! on the owner's live server.
mod fake;

use cockpit_tui::data::tmux_set;
use cockpit_tui::push::Push;
/// COCKPIT_* are process-global and cargo runs tests on threads, so every test that
/// touches them serialises on fake's environment lock and puts them back on the way out.
struct Env<'a>(&'a fake::EnvHeld, Vec<(&'static str, Option<String>)>);

impl<'a> Env<'a> {
    fn set(held: &'a fake::EnvHeld, vars: &[(&'static str, &str)]) -> Self {
        let old = vars.iter().map(|(k, _)| (*k, std::env::var(k).ok())).collect();
        for (k, v) in vars {
            // SAFETY: fake's environment lock is held for the whole lifetime of this guard.
            unsafe { fake::set_var(held, k, v) };
        }
        Env(held, old)
    }
}

impl Drop for Env<'_> {
    fn drop(&mut self) {
        for (k, v) in &self.1 {
            // SAFETY: as above.
            unsafe {
                match v {
                    Some(v) => fake::set_var(self.0, k, v),
                    None => fake::remove_var(self.0, k),
                }
            }
        }
    }
}

/// A stand-in tmux that records its argv and runs nothing.
fn shim(dir: &std::path::Path) -> (String, std::path::PathBuf) {
    let (bin, log) = (dir.join("tmux"), dir.join("argv"));
    fake::write_exec(&bin, &format!("#!/bin/sh\nprintf '%s\\n' \"$*\" >> {}\n", log.display()));
    (bin.display().to_string(), log)
}

/// A private scratch dir, the shared guard: removed on a pass and on a failing
/// assert's unwind (#543).
fn scratch(tag: &str) -> fake::Scratch {
    let name = format!("cockpit-tui-{tag}-{}", std::process::id());
    fake::Scratch::fresh(std::env::temp_dir().join(name))
}

/// #543: the scratch dir goes on every exit path, a failing assert's unwind included.
#[test]
fn a_scratch_dir_is_removed_on_a_pass_and_on_a_panic() {
    let kept = scratch("guard-pass");
    let passed = kept.to_path_buf();
    assert!(passed.is_dir(), "{passed:?} was never created");
    drop(kept);
    let d = scratch("guard-panic");
    let panicked = d.to_path_buf();
    assert!(panicked.is_dir(), "{panicked:?} was never created");
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _d = d;
        panic!("an assert failed");
    }))
    .unwrap_err();
    assert!(!passed.exists() && !panicked.exists(), "{passed:?} {panicked:?}");
}

#[test]
fn readonly_writes_nothing_not_even_the_wake_channel() {
    let held = fake::env_lock();
    let dir = scratch("ro");
    let (bin, log) = shim(&dir);
    let _env = Env::set(&held, &[("COCKPIT_TMUX", &bin), ("COCKPIT_READONLY", "1")]);

    tmux_set(&["set-option", "-g", "@cockpit_board_wake", "1234"]);
    drop(Push::start()); // start lists its channel, Drop unlists it; neither may run

    assert!(!log.exists(), "COCKPIT_READONLY still wrote: {:?}", std::fs::read_to_string(&log));
}

/// The negative half: without it the same call does reach tmux, so the test
/// above is not passing because the shim is broken.
#[test]
fn without_readonly_the_write_reaches_tmux() {
    let held = fake::env_lock();
    let dir = scratch("rw");
    let (bin, log) = shim(&dir);
    let _env = Env::set(&held, &[("COCKPIT_TMUX", &bin), ("COCKPIT_READONLY", "")]);

    tmux_set(&["set-option", "-g", "@cockpit_board_wake", "1234"]);

    assert_eq!(
        std::fs::read_to_string(&log).unwrap().trim(),
        "-u set-option -g @cockpit_board_wake 1234"
    );
}
