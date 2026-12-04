//! The process's one panic hook (#2119). The release profile unwinds, so that the hook dispatcher
//! #2119 brings can catch one plugin's panic with `catch_unwind`. Every panic still ends the
//! process by SIGABRT, as `panic = "abort"` ended it: [`install`]'s hook calls the hook before it,
//! std's default, which prints the message, then [`std::process::abort`]. A screen that takes the
//! terminal sets its own hook over it (`backend::init`, `pick::open_screen`, `Push::start`), which
//! restores the terminal and then calls the one before. So a panic on any thread restores, prints
//! and dies, in that order, and no unwind reaches a `Drop`.

/// Sets the process's panic hook: the hook before it, then [`std::process::abort`]. main calls it
/// first, before anything can panic or set a hook of its own.
pub fn install() {
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        before(info);
        std::process::abort();
    }));
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::process::{Command, ExitStatus, Stdio};

    /// The child half of the rows below. With `PANICS_CHILD` unset it returns, so a plain run
    /// passes it. `worker` installs the hook and panics on a spawned thread while main waits for
    /// it, as a board's worker would. `wrapped` installs it, sets a hook over it that writes
    /// `zz restored` first, as `backend::init` does, and panics. Any other value fails before the
    /// hook is in, so a misspelt mode cannot pass.
    #[test]
    fn child() {
        let Ok(how) = std::env::var("PANICS_CHILD") else {
            return;
        };
        assert!(["worker", "wrapped"].contains(&how.as_str()), "no child mode {how:?}");
        super::install();
        if how == "worker" {
            fn worker() {
                panic!("zz worker");
            }
            let _ = std::thread::spawn(worker).join();
            // reached only when the worker's panic left the process running
            std::process::exit(3);
        }
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            eprintln!("zz restored");
            before(info);
        }));
        panic!("zz main");
    }

    /// The child half as `how`, with no core file: its exit status and its stderr.
    fn run(how: &str) -> (ExitStatus, String) {
        let mut c = Command::new(std::env::current_exe().unwrap());
        c.args(["--exact", "hook::panics::tests::child", "--test-threads=1", "--nocapture"])
            .env("PANICS_CHILD", how)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        // SAFETY: setrlimit reads one struct and is async-signal-safe. No core file for an abort
        // that is meant.
        unsafe {
            c.pre_exec(|| {
                libc::setrlimit(libc::RLIMIT_CORE, &libc::rlimit { rlim_cur: 0, rlim_max: 0 });
                Ok(())
            })
        };
        let o = c.output().unwrap();
        (o.status, String::from_utf8_lossy(&o.stderr).into_owned())
    }

    /// A panic on a thread that is not main, as in a board's worker, ends the whole process by
    /// SIGABRT, as under `panic = "abort"`. An unwind would end that thread alone.
    #[test]
    fn a_worker_threads_panic_ends_the_process_by_sigabrt() {
        let (status, err) = run("worker");
        assert_eq!(status.signal(), Some(libc::SIGABRT), "{status:?} {err}");
        assert!(err.contains("zz worker"), "{err}");
    }

    /// A hook set over it, as a screen's terminal restore is, runs first, then std's message,
    /// then the abort.
    #[test]
    fn a_hook_set_over_it_runs_first_then_the_message_then_the_abort() {
        let (status, err) = run("wrapped");
        assert_eq!(status.signal(), Some(libc::SIGABRT), "{status:?} {err}");
        let (restored, message) = (err.find("zz restored"), err.find("panicked at"));
        assert!(matches!((restored, message), (Some(r), Some(m)) if r < m), "{err}");
    }
}
