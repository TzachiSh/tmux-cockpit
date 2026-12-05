//! The process's one panic hook (#2119). The release profile unwinds, so that the hook dispatcher
//! #2119 brings can catch one plugin's panic with `catch_unwind`. Every panic still ends the
//! process by SIGABRT, as `panic = "abort"` ended it: [`install`]'s hook runs the cleanups given to
//! [`on_panic`], newest first, then the hook before it, std's default, which prints the message,
//! then [`std::process::abort`]. A screen that takes the terminal gives its restore to [`on_panic`]
//! (`backend::init`, `pick::open_screen`, `Push::start`) and sets no hook of its own: between a
//! `take_hook` and a `set_hook` std's default hook is in, and a panic on another thread there would
//! end that thread alone (#2125). So a panic on any thread restores, prints and dies, in that
//! order, and no unwind reaches a `Drop`.
use std::sync::{Mutex, PoisonError};

/// One cleanup the hook runs before the message.
type Cleanup = Box<dyn Fn() + Send>;

/// The cleanups, oldest first. [`on_panic`] adds one and nothing takes one out, so each stays for
/// the process's life, as a hook set over another did. The hook runs them under this lock, and
/// three rules of std 1.88 keep that safe:
///
/// - Re-entry. On a thread that already holds it, `lock` "will not return on the second call (it
///   might panic or deadlock, for example)"
///   ([Mutex::lock](https://doc.rust-lang.org/1.88.0/std/sync/struct.Mutex.html#method.lock)), so
///   nothing may panic while the lock is held. [`on_panic`] holds it for one `Vec::push` of a box
///   made before it, and a push that finds no memory does not unwind: the default is to "print a
///   message to standard error and abort the process"
///   ([handle_alloc_error](https://doc.rust-lang.org/1.88.0/std/alloc/fn.handle_alloc_error.html)).
/// - A cleanup's own panic. std does not run the hook again for it: a panic while the hook runs
///   prints "thread panicked while processing panic. aborting." and aborts
///   ([panicking.rs:801-822](https://doc.rust-lang.org/1.88.0/src/std/panicking.rs.html#801-822)).
///   The process still dies by SIGABRT, and the later cleanups and the message are skipped.
/// - Poisoning. "a mutex is considered poisoned whenever a thread panics while holding the mutex"
///   ([Mutex](https://doc.rust-lang.org/1.88.0/std/sync/struct.Mutex.html)), and a guard poisons
///   on its drop only when a panic began after it was taken
///   ([poison.rs:125 and :133](https://doc.rust-lang.org/1.88.0/src/std/sync/poison.rs.html#125)).
///   The hook takes its guard while its thread panics, and never drops it, as the process aborts.
///   [`on_panic`]'s guard sees no panic, as above. So the lock is never poisoned. Each lock still
///   reads through [`PoisonError::into_inner`], as std reads its own hook lock on the panic path
///   ([panicking.rs:824](https://doc.rust-lang.org/1.88.0/src/std/panicking.rs.html#824)). That
///   reads this same list, never a second one.
static CLEANUPS: Mutex<Vec<Cleanup>> = Mutex::new(Vec::new());

/// Sets the process's panic hook: the cleanups, newest first, then the hook before it, then
/// [`std::process::abort`]. main calls it first, before any thread starts.
pub fn install() {
    let message = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let cleanups = CLEANUPS.lock().unwrap_or_else(PoisonError::into_inner);
        for f in cleanups.iter().rev() {
            f();
        }
        message(info);
        std::process::abort();
    }));
}

/// Gives `f` to the hook, which runs it on a panic on any thread, before the message. The newest
/// runs first, so the terminal restore of a screen opened after `Push::start` runs before the
/// board's channel cleanup, the order #2119 gives.
pub fn on_panic(f: impl Fn() + Send + 'static) {
    let f: Cleanup = Box::new(f);
    CLEANUPS.lock().unwrap_or_else(PoisonError::into_inner).push(f);
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::process::{Command, ExitStatus, Stdio};

    fn worker() {
        panic!("zz worker");
    }

    /// The child half of the rows below. With `PANICS_CHILD` unset it returns, so a plain run
    /// passes it. Each mode installs the hook first. `worker` panics on a spawned thread while main
    /// waits for it, as a board's worker would. `cleanups` gives the hook two cleanups on main
    /// first, which write `zz first` and `zz second`. `screen` calls `backend::init`, which gives
    /// its restore and then fails, as the child has no terminal, and panics on main. Any other value
    /// fails before the hook is in, so a misspelt mode cannot pass.
    #[test]
    fn child() {
        let Ok(how) = std::env::var("PANICS_CHILD") else {
            return;
        };
        assert!(["worker", "cleanups", "screen"].contains(&how.as_str()), "no child mode {how:?}");
        super::install();
        if how == "screen" {
            assert!(crate::backend::init(false, false).is_err(), "the child has a terminal");
            panic!("zz main");
        }
        if how == "cleanups" {
            super::on_panic(|| eprintln!("zz first"));
            super::on_panic(|| eprintln!("zz second"));
        }
        let _ = std::thread::spawn(worker).join();
        // reached only when the worker's panic left the process running
        std::process::exit(3);
    }

    /// The child half as `how`, in a session of its own and with no core file: its exit status,
    /// stdout and stderr.
    fn run(how: &str) -> (ExitStatus, String, String) {
        let mut c = Command::new(std::env::current_exe().unwrap());
        c.args(["--exact", "panics::tests::child", "--test-threads=1", "--nocapture"])
            .env("PANICS_CHILD", how)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // SAFETY: setsid and setrlimit are async-signal-safe, and setrlimit reads one struct. With
        // no controlling terminal, `screen` cannot take a real one. No core file for an abort that
        // is meant.
        unsafe {
            c.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                libc::setrlimit(libc::RLIMIT_CORE, &libc::rlimit { rlim_cur: 0, rlim_max: 0 });
                Ok(())
            })
        };
        let o = c.output().unwrap();
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        (o.status, text(&o.stdout), text(&o.stderr))
    }

    /// A panic on a thread that is not main, as in a board's worker, ends the whole process by
    /// SIGABRT, as under `panic = "abort"`. An unwind would end that thread alone.
    #[test]
    fn a_worker_threads_panic_ends_the_process_by_sigabrt() {
        let (status, _, err) = run("worker");
        assert_eq!(status.signal(), Some(libc::SIGABRT), "{status:?} {err}");
        assert!(err.contains("zz worker"), "{err}");
    }

    /// The cleanups given on main run when a worker panics, newest first, as a board's terminal
    /// restore runs before its channel cleanup. Then std's message, then the abort.
    #[test]
    fn the_cleanups_run_newest_first_then_the_message_then_the_abort() {
        let (status, _, err) = run("cleanups");
        assert_eq!(status.signal(), Some(libc::SIGABRT), "{status:?} {err}");
        let at = |s: &str| err.find(s);
        let order = (at("zz second"), at("zz first"), at("panicked at"));
        assert!(matches!(order, (Some(a), Some(b), Some(c)) if a < b && b < c), "{err}");
    }

    /// A panic once `backend::init` has run restores the terminal, then dies by SIGABRT after the
    /// message: init gives its restore to the hook before it touches the terminal. The restore
    /// leaves the alternate screen on stdout, as ratatui's does.
    #[test]
    fn a_panic_after_backend_init_restores_the_terminal_then_aborts() {
        let (status, out, err) = run("screen");
        assert_eq!(status.signal(), Some(libc::SIGABRT), "{status:?} {err}");
        assert!(out.contains("\x1b[?1049l"), "{out:?}");
        assert!(err.contains("zz main") && err.contains("panicked at"), "{err}");
    }
}
