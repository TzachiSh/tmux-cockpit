//! The lock a tui test binary writes and reads its environment under (#1110), and the
//! writers of that environment that take its token (#1132). `fake` re-exports all of it,
//! so a test says `fake::env_lock()` and `fake::set_var(&held, ..)`. `tui/clippy.toml`
//! names `std::env::set_var`, `std::env::remove_var` and libc's writers, and
//! `tui/Cargo.toml` forbids the lint, so the tui package writes only through this crate.
//! A crate of its own, outside the package, where that forbid does not reach; std alone.
//! Its two writers are the only ones, and nothing lints this crate: a change here is
//! reviewed as the one root of trust (docs/contributing/testing.md).

use std::cell::Cell;
use std::ffi::OsStr;
use std::sync::{Mutex, MutexGuard};

/// The one environment lock of a test binary. Private: [`env_lock`] is the only way in,
/// so every holder is known to its own thread.
static ENV: Mutex<()> = Mutex::new(());

thread_local! {
    /// Whether this thread holds [`ENV`], through an [`EnvHeld`].
    static HOLDS: Cell<bool> = const { Cell::new(false) };
}

/// Proof that this thread holds the binary's environment lock. Only [`env_lock`] makes
/// one, so a `_held` check handed it reads under that lock and no other: a guard of
/// another `Mutex<()>` is not one. That holds for safe code alone. An `unsafe` block can
/// make one without the lock, by a `transmute` of another `MutexGuard<'_, ()>` or a
/// `ptr::read` copy of a token kept after the real one drops (#1147). So the token
/// catches a mistake, not a forgery: only a review of the diff sees one.
pub struct EnvHeld {
    _guard: MutexGuard<'static, ()>,
}

impl Drop for EnvHeld {
    fn drop(&mut self) {
        HOLDS.set(false);
    }
}

/// Takes the binary's environment lock for the life of the token. A lock left poisoned
/// by a holder that panicked is taken all the same: each holder puts its variables back
/// in a `Drop` that runs before the token's, and the next check is to give its own
/// refusal, not a poison panic. A thread that holds it must not join, or wait for the end
/// of, a thread that calls the guard-less check `fake::checked_tmux`, or through it
/// `fake::fixed_env` and `fake::Server::start`: that call waits for this lock and the join
/// for the call, for ever. No test does. `fake::fixed_env` and `fake::Server::start` check
/// under this lock and let it go before the tmux that follows (`fixed_env` takes it again
/// for its own write), so a binary that writes TMUX or TMUX_TMPDIR in its own process must
/// not call them: a sibling's value could reach that tmux. None does.
/// On a thread that holds it already the take would wait for itself, so that call panics
/// instead, naming what the holder does (#1132).
pub fn env_lock() -> EnvHeld {
    if HOLDS.get() {
        panic!("fake::env_lock() on a thread that holds it: lend that token instead (#1132)");
    }
    let guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
    HOLDS.set(true);
    EnvHeld { _guard: guard }
}

/// The lock for the read of a guard-less check named `form`, recovered as in [`env_lock`].
/// On a thread that holds it already the take would wait for itself, so that call panics
/// instead, naming what the caller does instead. For `fake`'s checks alone: the guard it
/// returns writes nothing.
pub fn for_check(form: &str) -> MutexGuard<'static, ()> {
    if HOLDS.get() {
        panic!(
            "fake::{form}() on a thread that holds fake::env_lock(): call it, or fake::fixed_env or \
             fake::Server::start that call it, before you take the lock (#1110)"
        );
    }
    ENV.lock().unwrap_or_else(|e| e.into_inner())
}

/// `std::env::set_var` under the binary's lock, which `_held` shows this thread holds.
///
/// # Safety
///
/// As for `std::env::set_var`: the lock keeps out every reader that takes it, but not a
/// read made by C code or by a thread that takes no lock.
pub unsafe fn set_var<K: AsRef<OsStr>, V: AsRef<OsStr>>(_held: &EnvHeld, key: K, value: V) {
    unsafe { std::env::set_var(key, value) }
}

/// `std::env::remove_var` under the binary's lock, which `_held` shows this thread holds.
///
/// # Safety
///
/// As for [`set_var`].
pub unsafe fn remove_var<K: AsRef<OsStr>>(_held: &EnvHeld, key: K) {
    unsafe { std::env::remove_var(key) }
}
